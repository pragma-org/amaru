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

use crate::{ProtocolParameters, ProtocolVersion, cbor, protocol_version, protocol_version::PROTOCOL_VERSION_12};

/// Expose the protocol version a CBOR decoding context operates at, so that decoders can
/// adapt their logic to the current protocol version.
pub trait HasProtocolVersion {
    fn protocol_version(&self) -> ProtocolVersion;
}

impl HasProtocolVersion for ProtocolVersion {
    fn protocol_version(&self) -> ProtocolVersion {
        *self
    }
}

/// Encode a value at the default protocol version, for code that has no protocol version at hand.
///
/// Use [`to_versioned_cbor`] when the protocol version of the value is known.
pub fn to_cbor<T: cbor::Encode<ProtocolVersion>>(value: &T) -> Vec<u8> {
    to_versioned_cbor(value, protocol_version::DEFAULT)
}

/// Encode a value at the given protocol version.
pub fn to_versioned_cbor<T: cbor::Encode<ProtocolVersion>>(value: &T, protocol_version: ProtocolVersion) -> Vec<u8> {
    cbor::to_cbor_with(value, &mut { protocol_version })
}

/// Decode a value at the default protocol version, for code that has no protocol version at hand. Bytes after the
/// value are ignored.
///
/// Use [`from_versioned_cbor`] when the protocol version of the bytes is known.
pub fn from_cbor<T: for<'d> cbor::Decode<'d, ProtocolVersion>>(bytes: &[u8]) -> Option<T> {
    from_versioned_cbor(bytes, protocol_version::DEFAULT)
}

/// Decode a value at the given protocol version.
pub fn from_versioned_cbor<T: for<'d> cbor::Decode<'d, ProtocolVersion>>(
    bytes: &[u8],
    protocol_version: ProtocolVersion,
) -> Option<T> {
    cbor::decode_with(bytes, &mut { protocol_version }).ok()
}

/// Decode a value at the default protocol version, and fail if bytes are left over.
///
/// Use [`from_versioned_cbor_no_leftovers`] when the protocol version of the bytes is known.
pub fn from_cbor_no_leftovers<T: for<'d> cbor::Decode<'d, ProtocolVersion>>(
    bytes: &[u8],
) -> Result<T, cbor::decode::Error> {
    from_versioned_cbor_no_leftovers(bytes, protocol_version::DEFAULT)
}

/// Decode a value at the given protocol version, and fail if bytes are left over.
pub fn from_versioned_cbor_no_leftovers<T: for<'d> cbor::Decode<'d, ProtocolVersion>>(
    bytes: &[u8],
    protocol_version: ProtocolVersion,
) -> Result<T, cbor::decode::Error> {
    cbor::from_cbor_no_leftovers_with(bytes, &mut { protocol_version })
}

/// Decode with a protocol version, without a mutable context.
pub trait DecoderExt<'b> {
    /// Decode a value at the given protocol version.
    fn decode_versioned<T: cbor::Decode<'b, ProtocolVersion>>(
        &mut self,
        protocol_version: ProtocolVersion,
    ) -> Result<T, cbor::decode::Error>;

    /// Decode a value at the default protocol version, for code that has no protocol version at hand.
    fn decode_default<T: cbor::Decode<'b, ProtocolVersion>>(&mut self) -> Result<T, cbor::decode::Error> {
        self.decode_versioned(protocol_version::DEFAULT)
    }
}

impl<'b> DecoderExt<'b> for cbor::Decoder<'b> {
    fn decode_versioned<T: cbor::Decode<'b, ProtocolVersion>>(
        &mut self,
        protocol_version: ProtocolVersion,
    ) -> Result<T, cbor::decode::Error> {
        self.decode_with(&mut { protocol_version })
    }
}

/// Encode with a protocol version, without a mutable context.
pub trait EncoderExt<W: cbor::encode::Write> {
    /// Encode a value at the given protocol version.
    fn encode_versioned<T: cbor::Encode<ProtocolVersion>>(
        &mut self,
        value: T,
        protocol_version: ProtocolVersion,
    ) -> Result<&mut Self, cbor::encode::Error<W::Error>>;

    /// Encode a value at the default protocol version, for code that has no protocol version at hand.
    fn encode_default<T: cbor::Encode<ProtocolVersion>>(
        &mut self,
        value: T,
    ) -> Result<&mut Self, cbor::encode::Error<W::Error>> {
        self.encode_versioned(value, protocol_version::DEFAULT)
    }
}

impl<W: cbor::encode::Write> EncoderExt<W> for cbor::Encoder<W> {
    fn encode_versioned<T: cbor::Encode<ProtocolVersion>>(
        &mut self,
        value: T,
        protocol_version: ProtocolVersion,
    ) -> Result<&mut Self, cbor::encode::Error<W::Error>> {
        self.encode_with(value, &mut { protocol_version })
    }
}

impl HasProtocolVersion for ProtocolParameters {
    fn protocol_version(&self) -> ProtocolVersion {
        self.protocol_version
    }
}

/// Decode a bytestring:
///
///  - Definite-length only below protocol version 12
///  - Indefinite-length (chunked) form from version 12 onwards.
///
/// This mirrors the `decodeBytes` function in the Haskell Cardano node.
///
/// See <https://github.com/IntersectMBO/cardano-ledger/blob/master/libs/cardano-ledger-binary/src/Cardano/Ledger/Binary/Decoding/Decoder.hs>
/// (`decodeBytes = ifDecoderVersionAtLeast (natVersion @12) ...`).
pub fn decode_bytes_v12<'b, C: HasProtocolVersion>(
    d: &mut cbor::Decoder<'b>,
    ctx: &C,
) -> Result<Cow<'b, [u8]>, cbor::decode::Error> {
    if ctx.protocol_version() >= PROTOCOL_VERSION_12 {
        amaru_minicbor_extra::decode_bytes(d)
    } else {
        #[allow(clippy::disallowed_methods)]
        Ok(Cow::Borrowed(d.bytes()?))
    }
}

/// Decode a text string:
///
///  - Definite-length only below protocol version 12
///  - Indefinite-length (chunked) form from version 12 onwards.
///
/// This mirrors the `decodeString` function in the Haskell Cardano node.
///
/// See <https://github.com/IntersectMBO/cardano-ledger/blob/master/libs/cardano-ledger-binary/src/Cardano/Ledger/Binary/Decoding/Decoder.hs>
/// (`decodeString = ifDecoderVersionAtLeast (natVersion @12) ...`).
pub fn decode_string_v12<'b, C: HasProtocolVersion>(
    d: &mut cbor::Decoder<'b>,
    ctx: &C,
) -> Result<Cow<'b, str>, cbor::decode::Error> {
    if ctx.protocol_version() >= PROTOCOL_VERSION_12 {
        amaru_minicbor_extra::decode_string(d)
    } else {
        #[allow(clippy::disallowed_methods)]
        Ok(Cow::Borrowed(d.str()?))
    }
}

/// Decode a heterogeneous CBOR array of exactly `len` elements:
///
///  - Definite-length only below protocol version 12
///  - Definite- or indefinite-length from version 12 onwards.
///
/// This mirrors the `Decode`/`RecD` combinator the Haskell Cardano node applies below version 12,
/// which checks for the closing break before reading any field and so rejects the indefinite form,
/// against `decodeRecordNamed` from version 12, which accepts both.
pub fn heterogeneous_array_v12<'b, C: HasProtocolVersion, A>(
    d: &mut cbor::Decoder<'b>,
    ctx: &mut C,
    len: u64,
    elems: impl FnOnce(&mut cbor::Decoder<'b>, &mut C) -> Result<A, cbor::decode::Error>,
) -> Result<A, cbor::decode::Error> {
    if ctx.protocol_version() >= PROTOCOL_VERSION_12 {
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
        assert!(before.decode_versioned::<crate::Bytes>(protocol_version::PROTOCOL_VERSION_11).is_err());
        let mut after = cbor::Decoder::new(CHUNKED);
        assert!(after.decode_versioned::<crate::Bytes>(PROTOCOL_VERSION_12).is_ok());

        let mut encoder = cbor::Encoder::new(Vec::new());
        encoder.encode_versioned(crate::Bytes::from(vec![1, 2]), PROTOCOL_VERSION_12).unwrap();
        assert_eq!(encoder.into_writer(), vec![0x42, 1, 2]);
    }

    #[test]
    fn the_default_variants_use_the_default_version() {
        let mut decoder = cbor::Decoder::new(CHUNKED);
        assert_eq!(
            decoder.decode_default::<crate::Bytes>().is_ok(),
            decoder_accepts_chunks_at(protocol_version::DEFAULT)
        );

        let mut encoder = cbor::Encoder::new(Vec::new());
        encoder.encode_default(crate::Bytes::from(vec![1, 2])).unwrap();
        assert_eq!(encoder.into_writer(), vec![0x42, 1, 2]);
    }

    fn decoder_accepts_chunks_at(version: ProtocolVersion) -> bool {
        cbor::Decoder::new(CHUNKED).decode_versioned::<crate::Bytes>(version).is_ok()
    }

    #[test]
    fn versions_before_12_decode_strictly() {
        let mut d = cbor::Decoder::new(CHUNKED);
        assert!(decode_bytes_v12(&mut d, &protocol_version::PROTOCOL_VERSION_11).is_err());
    }
}
