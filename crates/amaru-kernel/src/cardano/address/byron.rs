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

use std::ops::Deref;

use sha3::{Digest, Sha3_256};

use crate::{BootstrapWitness, BytesExt, Hash, Hasher, Network, ToCbor, cbor, hash};

const CRC: crc::Crc<u32> = crc::Crc::<u32>::new(&crc::CRC_32_ISO_HDLC);

// -------------------------------------------------------------------------------------------------
// ByronAddress
// -------------------------------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, std::hash::Hash, serde::Serialize, serde::Deserialize)]
pub struct ByronAddress(AddressPayload);

impl Deref for ByronAddress {
    type Target = AddressPayload;
    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

impl ByronAddress {
    pub fn from_bytes(value: &[u8]) -> Option<Self> {
        value.decode_no_leftovers().ok()
    }

    /// Re-compute an address (verification key) root from a transaction witness.
    ///
    /// The chain code is hashed as-is even when it is not 32 bytes long so that such a
    /// witness yields the same root with the Haskell implementation and Amaru.
    pub fn root(witness: &BootstrapWitness) -> Hash<28> {
        // Serialised `SpendingData::VerificationKey`, with the byte string length pinned to 64
        // regardless of the actual chain code length.
        let mut xpub = vec![0x82, 0x00, 0x58, 0x40];
        xpub.extend_from_slice(&witness.public_key[..]);
        xpub.extend_from_slice(&witness.chain_code[..]);

        AddressPayload::root_from_raw(AddressType::VerificationKey, &xpub, witness.attributes.as_slice())
    }

    // Tries to decode an address from its hex representation
    pub fn from_base58(value: &str) -> Option<Self> {
        let bytes = base58::FromBase58::from_base58(value).ok()?;
        Self::from_bytes(&bytes)
    }

    /// Gets a numeric id describing the type of the address
    pub fn typeid(&self) -> u8 {
        0b1000
    }

    pub fn to_base58(&self) -> String {
        let bytes = self.to_vec();
        base58::ToBase58::to_base58(bytes.as_slice())
    }

    pub fn to_hex(&self) -> String {
        let bytes = self.to_vec();
        hex::encode(bytes)
    }

    pub fn to_vec(&self) -> Vec<u8> {
        self.encode()
    }

    /// According to the Byron address specification, the attributes can optionally contain a u32
    /// network discriminant, identifying a specific testnet network.
    ///
    /// When decoding Byron address attributes, the Haskell node defaults NetworkMagic to
    /// NetworkMainOrStage, unless otherwise specified. The discriminant can be any `NetworkMagic`
    /// (sometimes referred to as `ProtocolMagic`), identifying a specific testnet. If present, it is
    /// Testnet(discriminant).
    ///
    /// It does not, notabtly, validate this discriminant, as evidenced by this conflicting Byron address on Preprod:
    ///
    /// - `2cWKMJemoBaiqkR9D1YZ2xQ2BhVxzauukrsxm8ttZUrto1f7kr5J1tD9uhtEtTc9U4PuF` (found in tx `9738801cc4f7e46bb3561a138a403fa8470e8a4faf2df5009023e7bbcdf09cb4`)
    ///
    /// This address encodes a `NetworkMagic` of `1097911063`. The `NetworkMagic` of Preprod is 1.
    ///
    /// As a result, since we are only checking the network of a Byron address for validation, we will
    /// mirror the Haskell node logic and disregard the discriminant when fetching the network from an
    /// address.
    ///
    /// Sources:
    ///
    /// - <https://raw.githubusercontent.com/cardano-foundation/CIPs/master/CIP-0019/CIP-0019-byron-addresses.cddl>
    /// - <https://book.world.dev.cardano.org/environments/preprod/byron-genesis.json>
    /// - <https://github.com/IntersectMBO/cardano-ledger/blob/2d1e94cf96d00ba0da53883c388fa0aba6d74624/eras/byron/ledger/impl/src/Cardano/Chain/Common/AddrAttributes.hs#L122-L144>
    /// - <https://github.com/IntersectMBO/cardano-ledger/blob/2d1e94cf96d00ba0da53883c388fa0aba6d74624/libs/cardano-ledger-core/src/Cardano/Ledger/Address.hs#L152>
    pub fn network(&self) -> Network {
        for (_, attribute) in self.attributes.iter() {
            if let AddressAttribute::NetworkTag(_) = attribute {
                return Network::Testnet;
            }
        }

        Network::Mainnet
    }
}

impl cbor::Encode<()> for ByronAddress {
    fn encode<W: cbor::encode::Write>(
        &self,
        e: &mut cbor::Encoder<W>,
        _: &mut (),
    ) -> Result<(), cbor::encode::Error<W::Error>> {
        e.array(2)?;
        e.tag(cbor::IanaTag::Cbor)?;
        let payload = ToCbor::encode(&self.0);
        let crc = CRC.checksum(&payload);
        e.bytes(&payload)?;
        e.u32(crc)?;
        Ok(())
    }
}

impl<'b> cbor::Decode<'b, ()> for ByronAddress {
    fn decode(d: &mut cbor::Decoder<'b>, _: &mut ()) -> Result<Self, cbor::decode::Error> {
        if d.array()? != Some(2) {
            return Err(cbor::decode::Error::message("Byron address must be a definite-length array of 2"));
        }

        if d.tag()? != cbor::IanaTag::Cbor.tag() {
            return Err(cbor::decode::Error::message("invalid tag for Byron address payload"));
        }

        // Conformance: the Haskell node reads the tag-24 payload with cborg's `decodeBytes`
        // (via `decodeCrcProtected`, always at the Byron protocol version), which rejects
        // indefinite-length byte strings, so we reject them too.
        #[expect(clippy::disallowed_methods)]
        let payload = d.bytes()?;
        let crc = d.u32()?;

        if CRC.checksum(payload) != crc {
            return Err(cbor::decode::Error::message("invalid Byron address checksum"));
        }

        Ok(Self(
            payload
                .decode_no_leftovers()
                .map_err(|e| cbor::decode::Error::message(format!("invalid Byron address payload: {e}")))?,
        ))
    }
}

/// Decode an item whose canonical encoding fits in its initial byte, as is the case for unsigned
/// integers below 24, and reject the same value spelled out over more bytes.
fn decode_single_byte<'b, T>(
    d: &mut cbor::Decoder<'b>,
    decode: impl FnOnce(&mut cbor::Decoder<'b>) -> Result<T, cbor::decode::Error>,
) -> Result<T, cbor::decode::Error> {
    let start = d.position();
    let item = decode(d)?;
    if d.position() != start + 1 {
        return Err(cbor::decode::Error::message("non-canonical length or integer in Byron address"));
    }
    Ok(item)
}

// -------------------------------------------------------------------------------------------------
// AddressPayload
// -------------------------------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, std::hash::Hash, serde::Serialize, serde::Deserialize)]
pub struct AddressPayload {
    pub root: Hash<28>,
    pub attributes: AddressAttributes,
    pub address_type: AddressType,
}

impl AddressPayload {
    pub fn new(address_type: AddressType, spending_data: &SpendingData, attributes: AddressAttributes) -> Self {
        let root = Self::root(address_type, spending_data, &attributes.encode());
        Self { root, attributes, address_type }
    }

    pub fn root(address_type: AddressType, spending_data: &SpendingData, raw_attributes: &[u8]) -> Hash<28> {
        Self::root_from_raw(address_type, &spending_data.encode(), raw_attributes)
    }

    fn root_from_raw(address_type: AddressType, raw_spending_data: &[u8], raw_attributes: &[u8]) -> Hash<28> {
        let mut sha3 = Sha3_256::new();

        // Hash the three-element CBOR array using the original spending data and attribute bytes.
        sha3.update([0x83]);
        sha3.update(address_type.encode());
        sha3.update(raw_spending_data);
        sha3.update(raw_attributes);

        Hasher::<224>::hash(&sha3.finalize())
    }
}

impl cbor::Encode<()> for AddressPayload {
    fn encode<W: cbor::encode::Write>(
        &self,
        e: &mut cbor::Encoder<W>,
        _: &mut (),
    ) -> Result<(), cbor::encode::Error<W::Error>> {
        e.array(3)?;

        e.encode(self.root)?;
        e.encode(&self.attributes)?;
        e.encode(self.address_type)?;

        Ok(())
    }
}

impl<'b> cbor::Decode<'b, ()> for AddressPayload {
    fn decode(d: &mut cbor::Decoder<'b>, _: &mut ()) -> Result<Self, cbor::decode::Error> {
        // Conformance: the Haskell node reads this triple with `decodeListLenOf`, which accepts a length written
        // with a longer head than needed, but not an indefinite-length array.
        if d.array()? != Some(3) {
            return Err(cbor::decode::Error::message("Byron address payload must be an array of 3"));
        }

        #[allow(clippy::disallowed_methods)]
        let root = hash::try_from_slice(d.bytes()?)
            .ok_or_else(|| cbor::decode::Error::message("invalid Byron address root size"))?;
        let attributes = d.decode()?;
        let address_type = d.decode()?;

        Ok(Self { root, attributes, address_type })
    }
}

// -------------------------------------------------------------------------------------------------
// AddressAttributes
// -------------------------------------------------------------------------------------------------

// NOTE: Byron address' attributes serialisation.
//
// Not using a map here to keep attributes in decoding order for re-serialisation.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, std::hash::Hash, serde::Serialize, serde::Deserialize)]
pub struct AddressAttributes(Vec<(u8, AddressAttribute)>);

impl Deref for AddressAttributes {
    type Target = Vec<(u8, AddressAttribute)>;
    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

impl cbor::Encode<()> for AddressAttributes {
    fn encode<W: cbor::encode::Write>(
        &self,
        e: &mut cbor::Encoder<W>,
        _: &mut (),
    ) -> Result<(), cbor::encode::Error<W::Error>> {
        e.map(self.0.len() as u64)?;

        for (k, v) in &self.0 {
            e.u8(*k)?;
            e.bytes(v.deref())?;
        }

        Ok(())
    }
}

impl<'b> cbor::Decode<'b, ()> for AddressAttributes {
    fn decode(d: &mut cbor::Decoder<'b>, _: &mut ()) -> Result<Self, cbor::decode::Error> {
        let Some(len) = d.map()? else {
            return Err(cbor::decode::Error::message("Byron address attributes must be a definite-length map"));
        };

        let mut attributes: Vec<(u8, AddressAttribute)> = Vec::new();
        for _ in 0..len {
            let k = d.u8()?;
            if attributes.last().is_some_and(|(previous, _)| k <= *previous) {
                return Err(cbor::decode::Error::message("Byron address attribute keys must be strictly increasing"));
            }

            #[expect(clippy::disallowed_methods, reason = "Byron requires definite-length byte strings")]
            let bytes = d.bytes()?.to_vec();
            attributes.push((
                k,
                match k {
                    1 => {
                        check_derivation_path(&bytes)?;
                        AddressAttribute::DerivationPath(bytes)
                    }
                    2 => {
                        check_network_magic(&bytes)?;
                        AddressAttribute::NetworkTag(bytes)
                    }
                    _ => AddressAttribute::Unknown(bytes),
                },
            ));
        }

        Ok(Self(attributes))
    }
}

/// Check that the derivation path attribute holds one definite-length byte string with the shortest head.
///
/// The Haskell node reads it with `decodeFull` and `decodeBytesCanonical`.
fn check_derivation_path(value: &[u8]) -> Result<(), cbor::decode::Error> {
    check_canonical_value(value, |d| {
        #[allow(clippy::disallowed_methods)]
        let len = d.bytes()?.len() as u64;
        Ok((len, len))
    })
    .map_err(|e| cbor::decode::Error::message(format!("invalid Byron address derivation path: {e}")))
}

/// Check that the network magic attribute holds one unsigned 32-bit integer with the shortest head.
///
/// The Haskell node reads it with `decodeFullDecoder` and `decodeWord32Canonical`.
fn check_network_magic(value: &[u8]) -> Result<(), cbor::decode::Error> {
    check_canonical_value(value, |d| Ok((u64::from(d.u32()?), 0)))
        .map_err(|e| cbor::decode::Error::message(format!("invalid Byron address network magic: {e}")))
}

/// Decode the single CBOR item held by an attribute value, and reject a head longer than needed or any byte after it.
///
/// `decode` returns the argument of the item's head (the value or the length) and the size of its content.
fn check_canonical_value(
    value: &[u8],
    decode: impl FnOnce(&mut cbor::Decoder<'_>) -> Result<(u64, u64), cbor::decode::Error>,
) -> Result<(), cbor::decode::Error> {
    let mut d = cbor::Decoder::new(value);
    let (argument, content_len) = decode(&mut d)?;
    if d.position() as u64 - content_len != cbor::shortest_head_len(argument) {
        return Err(cbor::decode::Error::message("non-canonical head"));
    }
    if d.position() != value.len() {
        return Err(cbor::decode::Error::message("bytes left after the value"));
    }
    Ok(())
}

// -------------------------------------------------------------------------------------------------
// AddressAttribute
// -------------------------------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, std::hash::Hash, serde::Serialize, serde::Deserialize)]
pub enum AddressAttribute {
    DerivationPath(#[serde(with = "crate::utils::serde::bytes")] Vec<u8>),
    NetworkTag(#[serde(with = "crate::utils::serde::bytes")] Vec<u8>),
    Unknown(#[serde(with = "crate::utils::serde::bytes")] Vec<u8>),
}

impl Deref for AddressAttribute {
    type Target = [u8];
    fn deref(&self) -> &Self::Target {
        match self {
            Self::DerivationPath(bytes) | Self::NetworkTag(bytes) | Self::Unknown(bytes) => bytes,
        }
    }
}

// -------------------------------------------------------------------------------------------------
// AddressType
// -------------------------------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, std::hash::Hash, serde::Serialize, serde::Deserialize)]
pub enum AddressType {
    VerificationKey,
    RedemptionVoucher,
}

impl<C> cbor::Encode<C> for AddressType {
    fn encode<W: cbor::encode::Write>(
        &self,
        e: &mut cbor::Encoder<W>,
        _: &mut C,
    ) -> Result<(), cbor::encode::Error<W::Error>> {
        e.u8(match self {
            Self::VerificationKey => 0,
            // 1 was for Script, never used, and eventually removed after the Byron reboot. No
            // longer parsable today.
            Self::RedemptionVoucher => 2,
        })?;

        Ok(())
    }
}

impl<'b, C> cbor::Decode<'b, C> for AddressType {
    fn decode(d: &mut cbor::Decoder<'b>, _: &mut C) -> Result<Self, cbor::decode::Error> {
        match decode_single_byte(d, cbor::Decoder::u8)? {
            0 => Ok(AddressType::VerificationKey),
            2 => Ok(AddressType::RedemptionVoucher),
            _ => Err(cbor::decode::Error::message("invalid legacy address type")),
        }
    }
}

// -------------------------------------------------------------------------------------------------
// SpendingData
// -------------------------------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd)]
pub enum SpendingData {
    /// A serialised (extended) Ed25519 key with its chain code (a.k.a XPub)
    VerificationKey([u8; 64]),
    /// A serialised Ed25519 key
    RedemptionVoucher([u8; 32]),
}

impl cbor::Encode<()> for SpendingData {
    fn encode<W: cbor::encode::Write>(
        &self,
        e: &mut cbor::Encoder<W>,
        _: &mut (),
    ) -> Result<(), cbor::encode::Error<W::Error>> {
        e.array(2)?;

        match self {
            Self::VerificationKey(x) => {
                e.u8(0)?;
                e.bytes(x)?;
            }
            Self::RedemptionVoucher(x) => {
                e.u8(2)?;
                e.bytes(x)?;
            }
        }

        Ok(())
    }
}

#[cfg(any(test, feature = "test-utils"))]
pub(super) mod fixtures {
    use proptest::prelude::*;

    use super::ByronAddress;
    #[cfg(test)]
    use super::cbor;

    impl Arbitrary for ByronAddress {
        type Parameters = ();
        type Strategy = BoxedStrategy<Self>;

        fn arbitrary_with(_: Self::Parameters) -> Self::Strategy {
            prop::sample::select(TEST_VECTORS.to_vec())
                .prop_filter_map("valid Byron address", ByronAddress::from_base58)
                .boxed()
        }
    }

    pub const TEST_VECTORS: [&str; 3] = [
        "37btjrVyb4KDXBNC4haBVPCrro8AQPHwvCMp3RFhhSVWwfFmZ6wwzSK6JK1hY6wHNmtrpTf1kdbva8TCneM2YsiXT7mrzT21EacHnPpz5YyUdj64na",
        "DdzFFzCqrht7PQiAhzrn6rNNoADJieTWBt8KeK9BZdUsGyX9ooYD9NpMCTGjQoUKcHN47g8JMXhvKogsGpQHtiQ65fZwiypjrC6d3a4Q",
        "Ae2tdPwUPEZLs4HtbuNey7tK4hTKrwNwYtGqp7bDfCy2WdR3P6735W5Yfpe",
    ];

    #[cfg(test)]
    pub fn address_with_indefinite_payload() -> Vec<u8> {
        let addr = ByronAddress::from_base58(TEST_VECTORS[0]).unwrap();
        let encoded = addr.to_vec();

        let mut d = cbor::Decoder::new(&encoded);
        d.array().unwrap();
        d.tag().unwrap();
        #[allow(clippy::disallowed_methods)]
        let payload = d.bytes().unwrap().to_vec();
        let crc = d.u32().unwrap();

        // Re-encode the same address with the tag-24 payload split into two indefinite-length
        // chunks; the CRC still matches, but the decoder must reject the chunked form.
        let mut lenient = Vec::new();
        let mut e = cbor::Encoder::new(&mut lenient);
        let (head, tail) = payload.split_at(payload.len() / 2);
        e.array(2).unwrap().tag(cbor::IanaTag::Cbor).unwrap().begin_bytes().unwrap();
        e.bytes(head).unwrap().bytes(tail).unwrap().end().unwrap();
        e.u32(crc).unwrap();
        lenient
    }
}

#[cfg(test)]
mod tests {
    use test_case::test_case;

    use super::{
        AddressAttributes, AddressPayload, AddressType, ByronAddress, CRC, SpendingData,
        fixtures::{TEST_VECTORS, address_with_indefinite_payload},
    };
    use crate::{BootstrapWitness, Bytes, BytesExt, ChainCode, cardano::fixed_bytes::FixedBytes, cbor, hash};

    #[test]
    fn redemption_voucher_root_matches_byron_encoding() {
        let payload = AddressPayload::new(
            AddressType::RedemptionVoucher,
            &SpendingData::RedemptionVoucher([0x11; 32]),
            AddressAttributes(vec![]),
        );
        assert_eq!(payload.root, hash!("57fa3d3fb69c0cc72e5ed31ba4836edc0ee637c49903a122e9bfb209"));
    }

    #[test]
    fn root_hashes_a_short_chain_code_as_is() {
        let witness = BootstrapWitness {
            public_key: FixedBytes::from([0x11; 32]),
            signature: FixedBytes::zeroes(),
            chain_code: ChainCode::from(vec![0x22; 31]),
            attributes: Bytes::from(vec![0xa0]),
        };

        assert_eq!(ByronAddress::root(&witness), hash!("d8f63978917c31cb9b692d6441a434f56e29779e86af070c564d1f71"));
    }

    #[test]
    fn roundtrip_base58() {
        for vector in TEST_VECTORS {
            let addr = ByronAddress::from_base58(vector).unwrap();
            let ours = addr.to_base58();
            assert_eq!(vector, ours);
        }
    }

    #[test]
    fn reject_indefinite_length_payload() {
        let lenient = address_with_indefinite_payload();
        assert!(ByronAddress::from_bytes(&lenient).is_none());
    }

    #[test]
    fn well_formed_envelope_with_invalid_payload() {
        let missing_attributes = payload(&[0x82], &root(), &[], &[0x00]);
        let bytes = envelope(&[0x82], &missing_attributes, &[]);
        let error = bytes.decode_no_leftovers::<ByronAddress>().unwrap_err();
        assert!(error.to_string().contains("array of 3"), "{error}");
    }

    #[test]
    fn rejects_invalid_checksum() {
        let mut bytes = envelope(&[0x82], &payload(&[0x83], &root(), &[0xa0], &[0x00]), &[]);
        *bytes.last_mut().unwrap() ^= 1;
        let error = bytes.decode_no_leftovers::<ByronAddress>().unwrap_err();
        assert!(error.to_string().contains("invalid Byron address checksum"), "{error}");
    }

    #[test_case(payload(&[0x83], &root(), &[0xa0], &[0x00]) => matches Ok(_))]
    #[test_case(payload(&[0x83], &root(), &[0xa2, 0x01, 0x41, 0x40, 0x02, 0x41, 0x00], &[0x02]) => matches Ok(_))]
    #[test_case(payload(&[0x9f], &root(), &[0xa0], &[0x00, 0xff]) => matches Err(e) if e.to_string().contains("array of 3"))]
    #[test_case(payload(&[0x98, 0x03], &root(), &[0xa0], &[0x00]) => matches Ok(_))]
    #[test_case(payload(&[0x83], &chunked_root(), &[0xa0], &[0x00]) => matches Err(_))]
    #[test_case(payload(&[0x83], &root(), &[0xbf, 0xff], &[0x00]) => matches Err(e) if e.to_string().contains("definite-length map"))]
    #[test_case(payload(&[0x83], &root(), &[0xa2, 0x01, 0x41, 0x40, 0x01, 0x41, 0x40], &[0x00]) => matches Err(e) if e.to_string().contains("strictly increasing"))]
    #[test_case(payload(&[0x83], &root(), &[0xa2, 0x02, 0x41, 0x00, 0x01, 0x41, 0x00], &[0x00]) => matches Err(e) if e.to_string().contains("strictly increasing"))]
    #[test_case(payload(&[0x83], &root(), &[0xa1, 0x01, 0x5f, 0x41, 0x00, 0xff], &[0x00]) => matches Err(_))]
    #[test_case(payload(&[0x83], &root(), &[0xa0], &[0x18, 0x00]) => matches Err(e) if e.to_string().contains("non-canonical"))]
    #[test_case(payload(&[0x83], &root(), &[0xa0], &[0x01]) => matches Err(e) if e.to_string().contains("invalid legacy address type"))]
    #[test_case(payload(&[0x83], &root(), &[0xa0], &[0x00, 0x00]) => matches Err(e) if e.to_string().contains("leftovers"))]
    fn decode_payload(bytes: Vec<u8>) -> Result<ByronAddress, cbor::decode::Error> {
        envelope(&[0x82], &bytes, &[]).decode_no_leftovers()
    }

    /// The derivation path (key 1) and the network magic (key 2) hold CBOR in a byte string. The
    /// Haskell node reads them with `decodeBytesCanonical` and `decodeWord32Canonical`, with no
    /// byte left after the value.
    #[test_case(&[0x01, 0x41, 0x40] => true                                      ; "empty derivation path")]
    #[test_case(&[0x01, 0x43, 0x42, 0x01, 0x02] => true                          ; "derivation path")]
    #[test_case(&[0x01, 0x41, 0xff] => false                                     ; "derivation path not a value")]
    #[test_case(&[0x01, 0x41, 0x01] => false                                     ; "derivation path not bytes")]
    #[test_case(&[0x01, 0x42, 0x58, 0x00] => false                               ; "derivation path wide head")]
    #[test_case(&[0x01, 0x42, 0x5f, 0xff] => false                               ; "derivation path indefinite")]
    #[test_case(&[0x01, 0x43, 0x41, 0x01, 0x00] => false                         ; "derivation path with a byte after")]
    #[test_case(&[0x02, 0x41, 0x00] => true                                      ; "small network magic")]
    #[test_case(&[0x02, 0x45, 0x1a, 0xff, 0xff, 0xff, 0xff] => true              ; "largest network magic")]
    #[test_case(&[0x02, 0x41, 0xff] => false                                     ; "network magic not a value")]
    #[test_case(&[0x02, 0x41, 0x40] => false                                     ; "network magic not unsigned")]
    #[test_case(&[0x02, 0x42, 0x18, 0x01] => false                               ; "network magic wide head")]
    #[test_case(&[0x02, 0x49, 0x1b, 0, 0, 0, 1, 0, 0, 0, 0] => false             ; "network magic above 32 bits")]
    #[test_case(&[0x02, 0x46, 0x1a, 0x2d, 0x96, 0x4a, 0x09, 0x00] => false       ; "network magic with a byte after")]
    #[test_case(&[0x03, 0x41, 0xff] => true                                      ; "unknown attribute")]
    fn decode_attribute(attribute: &[u8]) -> bool {
        let attributes = [&[0xa1], attribute].concat();
        let bytes = payload(&[0x83], &root(), &attributes, &[0x00]);
        ByronAddress::from_bytes(&envelope(&[0x82], &bytes, &[])).is_some()
    }

    #[test_case(envelope(&[0x82], &payload(&[0x83], &root(), &[0xa0], &[0x00]), &[]) => matches Ok(_))]
    #[test_case(envelope(&[0x9f], &payload(&[0x83], &root(), &[0xa0], &[0x00]), &[0xff]) => matches Err(e) if e.to_string().contains("array of 2"))]
    #[test_case(envelope(&[0x82], &payload(&[0x83], &root(), &[0xa0], &[0x00]), &[0x00]) => matches Err(e) if e.to_string().contains("leftovers"))]
    fn decode_address(bytes: Vec<u8>) -> Result<ByronAddress, cbor::decode::Error> {
        bytes.decode_no_leftovers()
    }

    // HELPERS

    fn root() -> Vec<u8> {
        [vec![0x58, 0x1c], vec![0x11; 28]].concat()
    }

    fn chunked_root() -> Vec<u8> {
        [vec![0x5f, 0x4e], vec![0x11; 14], vec![0x4e], vec![0x11; 14], vec![0xff]].concat()
    }

    fn payload(head: &[u8], root: &[u8], attributes: &[u8], address_type: &[u8]) -> Vec<u8> {
        [head, root, attributes, address_type].concat()
    }

    fn envelope(head: &[u8], payload: &[u8], tail: &[u8]) -> Vec<u8> {
        let mut inner = Vec::new();
        let mut e = cbor::Encoder::new(&mut inner);
        e.tag(cbor::IanaTag::Cbor).unwrap().bytes(payload).unwrap().u32(CRC.checksum(payload)).unwrap();
        [head, inner.as_slice(), tail].concat()
    }
}
