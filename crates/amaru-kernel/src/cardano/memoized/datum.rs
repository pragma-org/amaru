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
use proptest::prelude::{Arbitrary, BoxedStrategy, Just, Strategy, any, prop_oneof};
use serde::ser::SerializeStruct;

use crate::{
    BytesExt, Hash, Legacy, MemoizedPlutusData,
    cbor::{self, IanaTag},
    size::DATUM,
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MemoizedDatum {
    None,
    Hash(Box<Hash<DATUM>>),
    Inline(Box<MemoizedPlutusData>),
}

impl From<Hash<DATUM>> for MemoizedDatum {
    fn from(hash: Hash<DATUM>) -> Self {
        Self::Hash(Box::new(hash))
    }
}

impl From<Option<Hash<DATUM>>> for MemoizedDatum {
    fn from(opt: Option<Hash<DATUM>>) -> Self {
        opt.map(MemoizedDatum::from).unwrap_or(MemoizedDatum::None)
    }
}

impl From<MemoizedPlutusData> for MemoizedDatum {
    fn from(data: MemoizedPlutusData) -> Self {
        Self::Inline(Box::new(data))
    }
}

impl serde::Serialize for MemoizedDatum {
    fn serialize<S: serde::ser::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            MemoizedDatum::None => None::<()>.serialize(serializer),
            MemoizedDatum::Hash(hash) => {
                let mut s = serializer.serialize_struct("MemoizedDatum::Hash", 1)?;
                s.serialize_field("Hash", &hash)?;
                s.end()
            }
            MemoizedDatum::Inline(data) => {
                let mut s = serializer.serialize_struct("MemoizedDatum::Data", 1)?;
                s.serialize_field("Data", &data)?;
                s.end()
            }
        }
    }
}

impl<'de> serde::Deserialize<'de> for MemoizedDatum {
    fn deserialize<D: serde::de::Deserializer<'de>>(deserializer: D) -> Result<MemoizedDatum, D::Error> {
        // TODO: rename those fields eventually to something less Rust-tainted.
        #[derive(serde::Deserialize)]
        enum PlaceholderDatum {
            Hash(Hash<DATUM>),
            Data(MemoizedPlutusData),
            #[serde(untagged)]
            Unit(()),
        }

        match serde::Deserialize::deserialize(deserializer)? {
            PlaceholderDatum::Unit(()) => Ok(MemoizedDatum::None),
            PlaceholderDatum::Hash(hash) => Ok(MemoizedDatum::from(hash)),
            PlaceholderDatum::Data(data) => Ok(MemoizedDatum::from(data)),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
#[repr(transparent)]
pub struct InlineData(pub MemoizedPlutusData);

impl From<InlineData> for MemoizedDatum {
    fn from(InlineData(data): InlineData) -> Self {
        Self::from(data)
    }
}

/// This data type requires a [DecodingContext](crate::cbor::HasDecodingContext):
/// - To decode data given a protocol version: as tagged CBOR in a transaction output.
/// - To decode data stored in the database: as the embedded datum in a UTxO entry.
impl<'b, C: cbor::HasDecodingContext> cbor::Decode<'b, C> for InlineData {
    fn decode(d: &mut cbor::Decoder<'b>, ctx: &mut C) -> Result<Self, cbor::decode::Error> {
        if d.tag()? != IanaTag::Cbor.tag() {
            return Err(cbor::decode::Error::message("unknown tag for a cbor-in-cbor payload"));
        }

        let payload = cbor::decode_bytes_v12(d, ctx)?;
        Ok(Self(payload.decode_with_no_leftovers(ctx)?))
    }
}

#[cfg(any(test, feature = "test-utils"))]
impl cbor::Encode<cbor::Storage> for InlineData {
    fn encode<W: cbor::encode::Write>(
        &self,
        e: &mut cbor::Encoder<W>,
        _ctx: &mut cbor::Storage,
    ) -> Result<(), cbor::encode::Error<W::Error>> {
        e.tag(IanaTag::Cbor)?;
        e.bytes(self.0.original_bytes())?;
        Ok(())
    }
}

/// This data type requires a [DecodingContext](crate::cbor::HasDecodingContext):
/// - To decode data given a protocol version: as a datum hash or inline datum in an output.
/// - To decode data stored in the database: as the datum in a UTxO entry.
impl<'b, C: cbor::HasDecodingContext> cbor::Decode<'b, C> for MemoizedDatum {
    fn decode(d: &mut cbor::Decoder<'b>, ctx: &mut C) -> Result<Self, cbor::decode::Error> {
        cbor::heterogeneous_array(d, |d, assert_len| {
            assert_len(2)?;
            let datum_option = d.u8()?;
            match datum_option {
                0 => {
                    let Legacy(datum) = d.decode_with(ctx)?;
                    Ok(datum)
                }
                1 => Ok(MemoizedDatum::from(d.decode_with::<C, InlineData>(ctx)?)),
                _ => Err(cbor::decode::Error::message(format!("unknown datum option: {}", datum_option))),
            }
        })
    }
}

/// This data type requires a [DecodingContext](crate::cbor::HasDecodingContext):
/// - To decode data given a protocol version: as the bare datum hash in a legacy output.
/// - To decode data stored in the database: as the hash in an array-encoded UTxO entry.
impl<'b, C: cbor::HasDecodingContext> cbor::Decode<'b, C> for Legacy<MemoizedDatum> {
    fn decode(d: &mut cbor::Decoder<'b>, ctx: &mut C) -> Result<Self, cbor::decode::Error> {
        let raw = cbor::decode_bytes_v12(d, ctx)?;
        let hash = Hash::<DATUM>::try_from(&raw[..]).map_err(|e| cbor::decode::Error::message(e.to_string()))?;
        Ok(Legacy(MemoizedDatum::from(hash)))
    }
}

/// This data type requires an [EncodingContext](crate::cbor::HasEncodingContext):
/// - To encode data given a protocol version: as the datum when measuring an output rebuilt from a snapshot.
/// - To encode data stored in the database: as the datum in a UTxO entry.
impl<C: cbor::HasEncodingContext> cbor::Encode<C> for MemoizedDatum {
    fn encode<W: cbor::encode::Write>(
        &self,
        e: &mut cbor::Encoder<W>,
        _ctx: &mut C,
    ) -> Result<(), cbor::encode::Error<W::Error>> {
        match &self {
            MemoizedDatum::None => (),
            MemoizedDatum::Hash(hash) => {
                e.array(2)?;
                e.u8(0)?;
                e.bytes(&hash[..])?;
            }
            MemoizedDatum::Inline(data) => {
                e.array(2)?;
                e.u8(1)?;
                e.tag(IanaTag::Cbor)?;
                e.bytes(data.original_bytes())?;
            }
        }

        Ok(())
    }
}

#[cfg(any(test, feature = "test-utils"))]
impl Arbitrary for MemoizedDatum {
    type Parameters = ();
    type Strategy = BoxedStrategy<Self>;

    fn arbitrary_with(_: Self::Parameters) -> Self::Strategy {
        prop_oneof![Just(MemoizedDatum::None), any::<Hash<DATUM>>().prop_map(MemoizedDatum::from)].boxed()
    }
}

#[cfg(test)]
mod tests {
    use test_case::test_case;

    use super::*;
    use crate::{BytesExt, protocol_version::PROTOCOL_VERSION_10};

    /// An inline datum is `[1, #6.24(bytes)]`, the byte string wrapping one Plutus datum.
    ///
    /// The ledger reads that payload with `decodeFull'`, so bytes left over after the datum make
    /// the whole thing invalid.
    #[test_case(&[0x82, 0x01, 0xd8, 0x18, 0x41, 0x00]             => matches Ok(_)  ; "exactly one datum")]
    #[test_case(&[0x82, 0x01, 0xd8, 0x18, 0x42, 0x00, 0x00]       => matches Err(_) ; "a second datum left over")]
    #[test_case(&[0x82, 0x01, 0xd8, 0x18, 0x42, 0x00, 0xff]       => matches Err(_) ; "junk left over")]
    fn inline_datum_must_consume_the_whole_payload(bytes: &[u8]) -> Result<MemoizedDatum, cbor::decode::Error> {
        let version = PROTOCOL_VERSION_10;
        bytes.decode_versioned_no_leftovers(&version)
    }
}
