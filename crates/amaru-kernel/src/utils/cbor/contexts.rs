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

use std::borrow::Cow;

#[cfg(any(test, feature = "test-utils"))]
use crate::protocol_version;
use crate::{
    ProtocolVersion, cbor,
    protocol_version::{PROTOCOL_VERSION_9, PROTOCOL_VERSION_12},
};

/// Protocol data follows the rules of its era. Stored data must remain readable across upgrades.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CodecContext {
    Protocol(ProtocolVersion),
    Storage,
}

impl CodecContext {
    /// Storage has no protocol version, so neither protocol comparison matches it.
    fn is_versioned_and_before(self, threshold: ProtocolVersion) -> bool {
        matches!(self, Self::Protocol(version) if version < threshold)
    }

    fn is_versioned_and_at_least(self, threshold: ProtocolVersion) -> bool {
        matches!(self, Self::Protocol(version) if version >= threshold)
    }

    fn is_storage(self) -> bool {
        matches!(self, Self::Storage)
    }
}

/// Context to select when decoding CBOR values.
///
/// Use this bound when the same data type can be decoded for a specific protocol version or
/// decoded from storage:
///
///  - A protocol version enforces the rules for the incoming data.
///  - Storage is more lenient. It must make sure that it can read older representations stored in the database.
pub trait HasDecodingContext {
    fn decoding_context(&self) -> CodecContext;

    /// Accept chunked strings and indefinite-length records.
    fn allows_indefinite_length(&self) -> bool {
        let context = self.decoding_context();
        context.is_versioned_and_at_least(PROTOCOL_VERSION_12) || context.is_storage()
    }

    /// Older stored outputs can represent a coin as a value with an empty policy map.
    fn allows_empty_multiasset(&self) -> bool {
        let context = self.decoding_context();
        context.is_versioned_and_before(PROTOCOL_VERSION_12) || context.is_storage()
    }

    fn allows_dijkstra_parameters(&self) -> bool {
        let context = self.decoding_context();
        context.is_versioned_and_at_least(PROTOCOL_VERSION_12) || context.is_storage()
    }

    fn allows_major_version_13(&self) -> bool {
        let context = self.decoding_context();
        context.is_versioned_and_at_least(PROTOCOL_VERSION_12) || context.is_storage()
    }

    fn requires_bounded_rationals(&self) -> bool {
        self.decoding_context().is_versioned_and_at_least(PROTOCOL_VERSION_12)
    }

    fn requires_fixed_vrf_output(&self) -> bool {
        self.decoding_context().is_versioned_and_at_least(PROTOCOL_VERSION_12)
    }

    fn requires_redeemer_map(&self) -> bool {
        self.decoding_context().is_versioned_and_at_least(PROTOCOL_VERSION_12)
    }

    fn requires_strict_address_pointer(&self) -> bool {
        self.decoding_context().is_versioned_and_at_least(PROTOCOL_VERSION_9)
    }
}

/// Context to select when encoding CBOR values.
pub trait HasEncodingContext {
    fn encoding_context(&self) -> CodecContext;
}

/// A CBOR context for persistent data, including previously validated blocks in cardano-node's immutable store.
/// It carries no protocol version.
#[derive(Debug, Clone, Copy)]
pub struct Storage;

impl HasEncodingContext for Storage {
    fn encoding_context(&self) -> CodecContext {
        CodecContext::Storage
    }
}

impl HasDecodingContext for Storage {
    fn decoding_context(&self) -> CodecContext {
        CodecContext::Storage
    }
}

impl HasEncodingContext for ProtocolVersion {
    fn encoding_context(&self) -> CodecContext {
        CodecContext::Protocol(*self)
    }
}

impl HasDecodingContext for ProtocolVersion {
    fn decoding_context(&self) -> CodecContext {
        CodecContext::Protocol(*self)
    }
}

/// Encode CBOR without a context.
pub trait ToCbor: cbor::Encode<()> + Sized {
    fn encode(&self) -> Vec<u8> {
        amaru_minicbor_extra::to_cbor(self)
    }
}

impl<T: cbor::Encode<()>> ToCbor for T {}

/// Encode a value with the context supplied by its enclosing encoder.
pub trait ToCborWith<C: HasEncodingContext>: cbor::Encode<C> + Sized {
    fn encode_with(&self, ctx: &mut C) -> Vec<u8> {
        amaru_minicbor_extra::to_cbor_with(self, ctx)
    }
}

impl<C: HasEncodingContext, T: cbor::Encode<C>> ToCborWith<C> for T {}

/// Encode persistent data (independently from a protocol version).
pub trait ToStoredCbor: cbor::Encode<Storage> + Sized {
    fn encode_stored(&self, storage: &Storage) -> Vec<u8> {
        self.encode_with(&mut { *storage })
    }

    /// Encode using the default storage context
    #[cfg(any(test, feature = "test-utils"))]
    fn encode_stored_default(&self) -> Vec<u8> {
        self.encode_stored(&Storage)
    }
}

impl<T: cbor::Encode<Storage>> ToStoredCbor for T {}

/// Encode a value with the CBOR rules for a protocol version.
pub trait ToVersionedCbor: cbor::Encode<ProtocolVersion> + Sized {
    /// Encode at the given protocol version.
    fn encode_versioned(&self, protocol_version: &ProtocolVersion) -> Vec<u8> {
        self.encode_with(&mut { *protocol_version })
    }

    /// Count the encoded bytes at the given protocol version without allocating an output buffer.
    fn count_bytes_versioned(&self, protocol_version: &ProtocolVersion) -> usize {
        cbor::count_bytes_with(self, &mut { *protocol_version })
    }

    /// Encode at the default protocol version when the version is unknown.
    #[cfg(any(test, feature = "test-utils"))]
    fn encode_versioned_default(&self) -> Vec<u8> {
        self.encode_versioned(&protocol_version::DEFAULT)
    }

    /// Count the encoded bytes at the default protocol version.
    #[cfg(any(test, feature = "test-utils"))]
    fn count_bytes_versioned_default(&self) -> usize {
        self.count_bytes_versioned(&protocol_version::DEFAULT)
    }
}

impl<T: cbor::Encode<ProtocolVersion>> ToVersionedCbor for T {}

/// Decode a single CBOR value from a byte slice.
pub trait BytesExt {
    /// Decode without a context, ignoring trailing bytes.
    fn decode<'b, T: cbor::Decode<'b, ()>>(&'b self) -> Result<T, cbor::decode::Error>;

    /// Decode with the supplied context, ignoring trailing bytes.
    fn decode_with<'b, C: HasDecodingContext, T: cbor::Decode<'b, C>>(
        &'b self,
        ctx: &mut C,
    ) -> Result<T, cbor::decode::Error>;

    /// Decode with the supplied context and reject trailing bytes.
    /// Embedded CBOR inherits the context of its enclosing transaction output or stored UTxO.
    fn decode_with_no_leftovers<C: HasDecodingContext, T: for<'d> cbor::Decode<'d, C>>(
        &self,
        ctx: &mut C,
    ) -> Result<T, cbor::decode::Error>;

    /// Decode without a context and reject trailing bytes.
    fn decode_no_leftovers<T: for<'d> cbor::Decode<'d, ()>>(&self) -> Result<T, cbor::decode::Error>;

    /// Decode at the given protocol version, ignoring trailing bytes.
    fn decode_versioned<T: for<'d> cbor::Decode<'d, ProtocolVersion>>(
        &self,
        version: &ProtocolVersion,
    ) -> Result<T, cbor::decode::Error>;

    /// Decode at the default protocol version, ignoring trailing bytes.
    #[cfg(any(test, feature = "test-utils"))]
    fn decode_versioned_default<T: for<'d> cbor::Decode<'d, ProtocolVersion>>(&self) -> Result<T, cbor::decode::Error> {
        self.decode_versioned(&protocol_version::DEFAULT)
    }

    /// Decode stored data, ignoring trailing bytes.
    fn decode_stored<'b, T: cbor::Decode<'b, Storage>>(&'b self, storage: &Storage) -> Result<T, cbor::decode::Error>;

    /// Decode with the default storage context, ignoring trailing bytes.
    #[cfg(any(test, feature = "test-utils"))]
    fn decode_stored_default<'b, T: cbor::Decode<'b, Storage>>(&'b self) -> Result<T, cbor::decode::Error> {
        self.decode_stored(&Storage)
    }

    /// Decode at the given protocol version and reject trailing bytes.
    fn decode_versioned_no_leftovers<T: for<'d> cbor::Decode<'d, ProtocolVersion>>(
        &self,
        version: &ProtocolVersion,
    ) -> Result<T, cbor::decode::Error>;

    /// Decode at the default protocol version and reject trailing bytes.
    #[cfg(any(test, feature = "test-utils"))]
    fn decode_versioned_default_no_leftovers<T: for<'d> cbor::Decode<'d, ProtocolVersion>>(
        &self,
    ) -> Result<T, cbor::decode::Error> {
        self.decode_versioned_no_leftovers(&protocol_version::DEFAULT)
    }

    /// Decode stored data and reject trailing bytes.
    fn decode_stored_no_leftovers<T: for<'d> cbor::Decode<'d, Storage>>(
        &self,
        storage: &Storage,
    ) -> Result<T, cbor::decode::Error>;

    /// Decode with the default storage context and reject trailing bytes.
    #[cfg(any(test, feature = "test-utils"))]
    fn decode_stored_default_no_leftovers<T: for<'d> cbor::Decode<'d, Storage>>(
        &self,
    ) -> Result<T, cbor::decode::Error> {
        self.decode_stored_no_leftovers(&Storage)
    }
}

impl BytesExt for [u8] {
    fn decode_with<'b, C: HasDecodingContext, T: cbor::Decode<'b, C>>(
        &'b self,
        ctx: &mut C,
    ) -> Result<T, cbor::decode::Error> {
        cbor::decode_with(self, ctx)
    }

    fn decode<'b, T: cbor::Decode<'b, ()>>(&'b self) -> Result<T, cbor::decode::Error> {
        cbor::decode(self)
    }

    fn decode_with_no_leftovers<C: HasDecodingContext, T: for<'d> cbor::Decode<'d, C>>(
        &self,
        ctx: &mut C,
    ) -> Result<T, cbor::decode::Error> {
        amaru_minicbor_extra::from_cbor_no_leftovers_with(self, ctx)
    }

    fn decode_no_leftovers<T: for<'d> cbor::Decode<'d, ()>>(&self) -> Result<T, cbor::decode::Error> {
        amaru_minicbor_extra::from_cbor_no_leftovers(self)
    }

    fn decode_versioned<T: for<'d> cbor::Decode<'d, ProtocolVersion>>(
        &self,
        version: &ProtocolVersion,
    ) -> Result<T, cbor::decode::Error> {
        self.decode_with(&mut { *version })
    }

    fn decode_versioned_no_leftovers<T: for<'d> cbor::Decode<'d, ProtocolVersion>>(
        &self,
        version: &ProtocolVersion,
    ) -> Result<T, cbor::decode::Error> {
        self.decode_with_no_leftovers(&mut { *version })
    }

    fn decode_stored<'b, T: cbor::Decode<'b, Storage>>(&'b self, storage: &Storage) -> Result<T, cbor::decode::Error> {
        self.decode_with(&mut { *storage })
    }

    fn decode_stored_no_leftovers<T: for<'d> cbor::Decode<'d, Storage>>(
        &self,
        storage: &Storage,
    ) -> Result<T, cbor::decode::Error> {
        self.decode_with_no_leftovers(&mut { *storage })
    }
}

/// Decode stored or protocol data without passing a mutable context.
pub trait DecoderExt<'b> {
    /// Decode persistent data, including representations written by older releases.
    fn decode_stored<T: cbor::Decode<'b, Storage>>(&mut self, storage: &Storage) -> Result<T, cbor::decode::Error>;

    /// Decode the next value with the default storage context.
    #[cfg(any(test, feature = "test-utils"))]
    fn decode_stored_default<T: cbor::Decode<'b, Storage>>(&mut self) -> Result<T, cbor::decode::Error> {
        self.decode_stored(&Storage)
    }

    /// Decode a value at the given protocol version.
    fn decode_versioned<T: cbor::Decode<'b, ProtocolVersion>>(
        &mut self,
        protocol_version: &ProtocolVersion,
    ) -> Result<T, cbor::decode::Error>;

    /// Decode a value at the default protocol version, for code that has no protocol version at hand.
    #[cfg(any(test, feature = "test-utils"))]
    fn decode_versioned_default<T: cbor::Decode<'b, ProtocolVersion>>(&mut self) -> Result<T, cbor::decode::Error> {
        self.decode_versioned(&protocol_version::DEFAULT)
    }
}

impl<'b> DecoderExt<'b> for cbor::Decoder<'b> {
    fn decode_stored<T: cbor::Decode<'b, Storage>>(&mut self, storage: &Storage) -> Result<T, cbor::decode::Error> {
        self.decode_with(&mut { *storage })
    }

    fn decode_versioned<T: cbor::Decode<'b, ProtocolVersion>>(
        &mut self,
        protocol_version: &ProtocolVersion,
    ) -> Result<T, cbor::decode::Error> {
        self.decode_with(&mut { *protocol_version })
    }
}

/// Encode stored or protocol data without passing a mutable context.
pub trait EncoderExt<W: cbor::encode::Write> {
    /// Encode persistent data independently of the active protocol version.
    fn encode_stored<T: cbor::Encode<Storage>>(
        &mut self,
        value: T,
        storage: &Storage,
    ) -> Result<&mut Self, cbor::encode::Error<W::Error>>;

    /// Encode persistent data independently of the active protocol version.
    #[cfg(any(test, feature = "test-utils"))]
    fn encode_stored_default<T: cbor::Encode<Storage>>(
        &mut self,
        value: T,
    ) -> Result<&mut Self, cbor::encode::Error<W::Error>> {
        self.encode_stored(value, &Storage)
    }

    /// Encode a value at the given protocol version.
    fn encode_versioned<T: cbor::Encode<ProtocolVersion>>(
        &mut self,
        value: T,
        protocol_version: &ProtocolVersion,
    ) -> Result<&mut Self, cbor::encode::Error<W::Error>>;

    /// Encode a value at the default protocol version, for code that has no protocol version at hand.
    #[cfg(any(test, feature = "test-utils"))]
    fn encode_versioned_default<T: cbor::Encode<ProtocolVersion>>(
        &mut self,
        value: T,
    ) -> Result<&mut Self, cbor::encode::Error<W::Error>> {
        self.encode_versioned(value, &protocol_version::DEFAULT)
    }
}

impl<W: cbor::encode::Write> EncoderExt<W> for cbor::Encoder<W> {
    fn encode_stored<T: cbor::Encode<Storage>>(
        &mut self,
        value: T,
        storage: &Storage,
    ) -> Result<&mut Self, cbor::encode::Error<W::Error>> {
        self.encode_with(value, &mut { *storage })
    }

    fn encode_versioned<T: cbor::Encode<ProtocolVersion>>(
        &mut self,
        value: T,
        protocol_version: &ProtocolVersion,
    ) -> Result<&mut Self, cbor::encode::Error<W::Error>> {
        self.encode_with(value, &mut { *protocol_version })
    }
}

/// Decode a bytestring:
///
///  - Definite-length only below protocol version 12
///  - Definite or chunked from version 12 onwards and in storage, which can contain both forms.
///
/// This mirrors the `decodeBytes` function in the Haskell Cardano node.
///
/// See <https://github.com/IntersectMBO/cardano-ledger/blob/master/libs/cardano-ledger-binary/src/Cardano/Ledger/Binary/Decoding/Decoder.hs>
/// (`decodeBytes = ifDecoderVersionAtLeast (natVersion @12) ...`).
pub fn decode_bytes_v12<'b, C: HasDecodingContext>(
    d: &mut cbor::Decoder<'b>,
    ctx: &C,
) -> Result<Cow<'b, [u8]>, cbor::decode::Error> {
    if ctx.allows_indefinite_length() {
        amaru_minicbor_extra::decode_bytes(d)
    } else {
        #[allow(clippy::disallowed_methods)]
        Ok(Cow::Borrowed(d.bytes()?))
    }
}

/// Decode a text string:
///
///  - Definite-length only below protocol version 12
///  - Definite or chunked from version 12 onwards and in storage, which can contain both forms.
///
/// This mirrors the `decodeString` function in the Haskell Cardano node.
///
/// See <https://github.com/IntersectMBO/cardano-ledger/blob/master/libs/cardano-ledger-binary/src/Cardano/Ledger/Binary/Decoding/Decoder.hs>
/// (`decodeString = ifDecoderVersionAtLeast (natVersion @12) ...`).
pub fn decode_string_v12<'b, C: HasDecodingContext>(
    d: &mut cbor::Decoder<'b>,
    ctx: &C,
) -> Result<Cow<'b, str>, cbor::decode::Error> {
    if ctx.allows_indefinite_length() {
        amaru_minicbor_extra::decode_string(d)
    } else {
        #[allow(clippy::disallowed_methods)]
        Ok(Cow::Borrowed(d.str()?))
    }
}

/// Decode a heterogeneous CBOR array of exactly `len` elements:
///
///  - Definite-length only below protocol version 12
///  - Definite or indefinite from version 12 onwards and in storage, which can contain both forms.
///
/// This mirrors the `Decode`/`RecD` combinator the Haskell Cardano node applies below version 12,
/// which checks for the closing break before reading any field and so rejects the indefinite form,
/// against `decodeRecordNamed` from version 12, which accepts both.
pub fn heterogeneous_array_v12<'b, C: HasDecodingContext, A>(
    d: &mut cbor::Decoder<'b>,
    ctx: &mut C,
    len: u64,
    elems: impl FnOnce(&mut cbor::Decoder<'b>, &mut C) -> Result<A, cbor::decode::Error>,
) -> Result<A, cbor::decode::Error> {
    if ctx.allows_indefinite_length() {
        amaru_minicbor_extra::heterogeneous_array(d, |d, assert_len| {
            assert_len(len)?;
            elems(d, ctx)
        })
    } else {
        amaru_minicbor_extra::heterogeneous_array_definite(d, len, |d| elems(d, ctx))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{cbor, protocol_version::PROTOCOL_VERSION_11};

    // (_ h'0102', h'0304')
    const CHUNKED: &[u8] = &[0x5f, 0x42, 0x01, 0x02, 0x42, 0x03, 0x04, 0xff];
    // h'01020304'
    const DEFINITE: &[u8] = &[0x44, 0x01, 0x02, 0x03, 0x04];

    // (_ "ab", "cd")
    const CHUNKED_TEXT: &[u8] = &[0x7f, 0x62, 0x61, 0x62, 0x62, 0x63, 0x64, 0xff];
    // "abcd"
    const DEFINITE_TEXT: &[u8] = &[0x64, 0x61, 0x62, 0x63, 0x64];

    #[test]
    fn byte_slice_decoders_can_require_the_entire_input() {
        let bytes = [1, 2];
        assert_eq!(bytes[..1].decode_no_leftovers::<u8>().unwrap(), 1);
        assert!(bytes.decode_no_leftovers::<u8>().is_err());
        assert_eq!(bytes.decode::<u8>().unwrap(), 1);
        assert_eq!(bytes.decode_with::<_, u8>(&mut Storage).unwrap(), 1);
        assert!(bytes.decode_with_no_leftovers::<_, u8>(&mut Storage).is_err());
        assert_eq!(bytes.decode_versioned_default::<u8>().unwrap(), 1);
        assert!(bytes.decode_versioned_default_no_leftovers::<u8>().is_err());
        assert_eq!(bytes.decode_versioned::<u8>(&PROTOCOL_VERSION_11).unwrap(), 1);
        assert!(bytes.decode_versioned_no_leftovers::<u8>(&PROTOCOL_VERSION_11).is_err());
        assert_eq!(cbor::Decoder::new(&bytes).decode_stored_default::<u8>().unwrap(), 1);
        assert_eq!(bytes.decode_stored_default::<u8>().unwrap(), 1);
        assert!(bytes.decode_stored_default_no_leftovers::<u8>().is_err());
    }

    #[test]
    fn value_and_stream_encoders_use_the_same_context() {
        let mut storage = Storage;
        let mut encoder = cbor::Encoder::new(Vec::new());
        encoder.encode_with(42u8, &mut storage).unwrap();
        assert_eq!(encoder.into_writer(), 42u8.encode_with(&mut storage));
    }

    #[test]
    fn decoder_reads_one_item_without_a_context() {
        let mut decoder = cbor::Decoder::new(&[1, 2]);
        assert_eq!(decoder.decode::<u8>().unwrap(), 1);
        assert_eq!(decoder.decode::<u8>().unwrap(), 2);
    }

    #[test]
    fn stored_helpers_only_require_storage_codecs() {
        fn roundtrip<T: cbor::Encode<Storage> + for<'b> cbor::Decode<'b, Storage>>(value: T) -> T {
            value.encode_stored_default().decode_stored_default().unwrap()
        }

        assert_eq!(roundtrip(PROTOCOL_VERSION_12), PROTOCOL_VERSION_12);
    }

    #[test]
    fn storage_accepts_both_set_encodings_and_keeps_writing_untagged_sets() {
        let set = crate::VecSet::try_from(vec![1u8, 2]).unwrap();
        let stored = set.encode_stored_default();
        let mut encoder = cbor::Encoder::new(Vec::new());
        encoder.encode_stored_default(&set).unwrap();
        assert_eq!(encoder.into_writer(), stored);
        let tagged = vec![0xd9, 0x01, 0x02, 0x82, 1, 2];
        assert_eq!(stored, [0x82, 1, 2]);
        for bytes in [stored, tagged] {
            assert_eq!(bytes.decode_stored_default::<crate::VecSet<u8>>().unwrap(), set);
        }
    }

    #[test]
    fn storage_accepts_indefinite_bytes_text_and_arrays() {
        let mut ctx = Storage;
        assert_eq!(decode_bytes_v12(&mut cbor::Decoder::new(CHUNKED), &ctx).unwrap().as_ref(), [1, 2, 3, 4]);
        assert_eq!(decode_string_v12(&mut cbor::Decoder::new(CHUNKED_TEXT), &ctx).unwrap(), "abcd");
        let mut decoder = cbor::Decoder::new(&[0x9f, 1, 0xff]);
        assert_eq!(heterogeneous_array_v12(&mut decoder, &mut ctx, 1, |d, _| d.u8()).unwrap(), 1);
    }

    #[test]
    fn bytes_always_encode_with_a_definite_length() {
        let bytes: crate::Bytes = CHUNKED.decode_versioned_no_leftovers(&PROTOCOL_VERSION_12).unwrap();
        let long = crate::Bytes::from(vec![0xab; 256]);
        let expected = [&[0x59, 0x01, 0x00][..], &[0xab; 256]].concat();

        for version in [PROTOCOL_VERSION_11, PROTOCOL_VERSION_12] {
            assert_eq!(bytes.encode_versioned(&version), DEFINITE);
            assert_eq!(long.encode_versioned(&version), expected);
        }
        assert_eq!(bytes.encode_stored_default(), DEFINITE);
        assert_eq!(long.encode_stored_default(), expected);
    }

    #[test]
    fn definite_bytes_decode_at_any_version() {
        for version in [PROTOCOL_VERSION_11, PROTOCOL_VERSION_12] {
            let mut d = cbor::Decoder::new(DEFINITE);
            assert_eq!(decode_bytes_v12(&mut d, &version).unwrap().as_ref(), [1, 2, 3, 4]);
        }
    }

    #[test]
    fn indefinite_bytes_rejected_below_version_12() {
        let mut d = cbor::Decoder::new(CHUNKED);
        assert!(decode_bytes_v12(&mut d, &PROTOCOL_VERSION_11).is_err());
    }

    #[test]
    fn indefinite_bytes_accepted_from_version_12() {
        let mut d = cbor::Decoder::new(CHUNKED);
        assert_eq!(decode_bytes_v12(&mut d, &PROTOCOL_VERSION_12).unwrap().as_ref(), [1, 2, 3, 4]);
    }

    #[test]
    fn definite_text_decodes_at_any_version() {
        for version in [PROTOCOL_VERSION_11, PROTOCOL_VERSION_12] {
            let mut d = cbor::Decoder::new(DEFINITE_TEXT);
            assert_eq!(decode_string_v12(&mut d, &version).unwrap().as_ref(), "abcd");
        }
    }

    #[test]
    fn chunked_text_is_rejected_before_version_12() {
        let mut d = cbor::Decoder::new(CHUNKED_TEXT);
        assert!(decode_string_v12(&mut d, &PROTOCOL_VERSION_11).is_err());
    }

    #[test]
    fn chunked_text_decodes_from_version_12() {
        let mut d = cbor::Decoder::new(CHUNKED_TEXT);
        assert_eq!(decode_string_v12(&mut d, &PROTOCOL_VERSION_12).unwrap().as_ref(), "abcd");
    }

    #[test]
    fn the_decoder_and_encoder_extensions_use_the_given_version() {
        // A byte string in chunks: refused before version 12, accepted from it.
        let mut before = cbor::Decoder::new(CHUNKED);
        assert!(before.decode_versioned::<crate::Bytes>(&protocol_version::PROTOCOL_VERSION_11).is_err());
        let mut after = cbor::Decoder::new(CHUNKED);
        assert!(after.decode_versioned::<crate::Bytes>(&PROTOCOL_VERSION_12).is_ok());

        let mut encoder = cbor::Encoder::new(Vec::new());
        encoder.encode_versioned(crate::Bytes::from(vec![1, 2]), &PROTOCOL_VERSION_12).unwrap();
        assert_eq!(encoder.into_writer(), vec![0x42, 1, 2]);
    }

    #[test]
    fn the_default_variants_use_the_default_version() {
        let mut decoder = cbor::Decoder::new(CHUNKED);
        assert_eq!(
            decoder.decode_versioned_default::<crate::Bytes>().is_ok(),
            decoder_accepts_chunks_at(protocol_version::DEFAULT)
        );

        let mut encoder = cbor::Encoder::new(Vec::new());
        encoder.encode_versioned_default(crate::Bytes::from(vec![1, 2])).unwrap();
        assert_eq!(encoder.into_writer(), vec![0x42, 1, 2]);
    }

    fn decoder_accepts_chunks_at(version: ProtocolVersion) -> bool {
        cbor::Decoder::new(CHUNKED).decode_versioned::<crate::Bytes>(&version).is_ok()
    }

    #[test]
    fn versions_before_12_decode_strictly() {
        let mut d = cbor::Decoder::new(CHUNKED);
        assert!(decode_bytes_v12(&mut d, &protocol_version::PROTOCOL_VERSION_11).is_err());
    }
}
