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

use std::{collections::BTreeSet, fmt::Debug, ops::Deref};

use crate::{
    BootstrapWitness, ByronAddress, Hash, Hasher, NativeScript, VerificationKeyWitness, cbor,
    protocol_version::PROTOCOL_VERSION_12, traits::HasScriptHash,
};

/// The vector held by a witness of a transaction, in the order in which it arrived.
///
/// - Before v12, a duplicate element is accepted and an empty set is refused.
/// - After v12, a duplicate element is refused and an empty set is accepted.
///
/// The CBOR representation is an array, optionally tagged with 258 before protocol version 12, and
/// always tagged afterwards.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct WitnessVec<T>(Vec<T>);

impl<T> WitnessVec<T> {
    pub fn into_vec(self) -> Vec<T> {
        self.0
    }
}

impl<T> From<Vec<T>> for WitnessVec<T> {
    fn from(vec: Vec<T>) -> Self {
        Self(vec)
    }
}

impl<T> AsRef<[T]> for WitnessVec<T> {
    fn as_ref(&self) -> &[T] {
        self.0.as_slice()
    }
}

impl<T> Deref for WitnessVec<T> {
    type Target = [T];

    fn deref(&self) -> &Self::Target {
        self.0.as_slice()
    }
}

impl<T> IntoIterator for WitnessVec<T> {
    type Item = T;
    type IntoIter = std::vec::IntoIter<T>;

    fn into_iter(self) -> Self::IntoIter {
        self.0.into_iter()
    }
}

impl<C, T> cbor::encode::Encode<C> for WitnessVec<T>
where
    C: cbor::HasProtocolVersion,
    T: WitnessIdentity + cbor::Encode<C>,
{
    fn encode<W: cbor::encode::Write>(
        &self,
        e: &mut cbor::Encoder<W>,
        ctx: &mut C,
    ) -> Result<(), cbor::encode::Error<W::Error>> {
        if ctx.protocol_version() >= PROTOCOL_VERSION_12 {
            e.tag(cbor::TAG_SET_258)?;
        }
        cbor::encode_variable_length_array(e, self.0.iter(), ctx)?;
        Ok(())
    }
}

impl<'b, C, T> cbor::Decode<'b, C> for WitnessVec<T>
where
    C: cbor::HasProtocolVersion,
    T: WitnessIdentity + cbor::Decode<'b, C>,
{
    fn decode(d: &mut cbor::Decoder<'b>, ctx: &mut C) -> Result<Self, cbor::decode::Error> {
        if d.datatype()? == cbor::Type::Tag {
            let expected_tag = cbor::TAG_SET_258;
            let found_tag = d.tag()?;
            if found_tag != expected_tag {
                return Err(cbor::decode::Error::tag_mismatch(expected_tag));
            }
        }

        let position = d.position();

        let vec: Vec<T> = d.decode_with(ctx)?;

        if ctx.protocol_version() >= PROTOCOL_VERSION_12 {
            if has_duplicate(&vec) {
                return Err(cbor::decode::Error::message("found duplicate elements in a witness set").at(position));
            }
        } else if vec.is_empty() {
            return Err(cbor::decode::Error::message("empty set when expecting at least one element").at(position));
        }

        Ok(Self(vec))
    }
}

impl<T> WitnessVec<T> {
    pub fn singleton(value: T) -> WitnessVec<T> {
        WitnessVec(vec![value])
    }
}

/// Whether two elements have the same identity, found in O(n log n) like the ledger does.
fn has_duplicate<T: WitnessIdentity>(elements: &[T]) -> bool {
    let mut seen = BTreeSet::new();
    !elements.iter().all(|element| seen.insert(element.identity()))
}

/// What makes two elements of a witness set the same element.
///
/// The ledger keeps these sets in a `Set` that is ordered by this identity, or in a `Map` that is keyed
/// by it, so two elements with the same identity are duplicates even if they differ in other fields.
pub trait WitnessIdentity {
    type Identity: Ord;

    fn identity(&self) -> Self::Identity;
}

/// The ledger orders verification key witnesses by the hash of the key, then by the hash of the signature.
impl WitnessIdentity for VerificationKeyWitness {
    type Identity = (Hash<28>, Hash<32>);

    fn identity(&self) -> Self::Identity {
        (Hasher::<224>::hash(&self.verification_key), Hasher::<256>::hash(&self.signature))
    }
}

/// The ledger orders bootstrap witnesses by the root of the address they sign for, and nothing else:
/// two bootstrap witnesses with the same root but different signatures are duplicates.
impl WitnessIdentity for BootstrapWitness {
    type Identity = Hash<28>;

    fn identity(&self) -> Self::Identity {
        ByronAddress::root(self)
    }
}

/// The ledger keys native scripts by their script hash, that is by the bytes they arrived with, so two
/// encodings of the same script are different elements.
impl WitnessIdentity for NativeScript {
    type Identity = Hash<28>;

    fn identity(&self) -> Self::Identity {
        self.script_hash()
    }
}

#[cfg(test)]
mod tests {
    use test_case::test_case;

    use super::*;
    use crate::protocol_version::{PROTOCOL_VERSION_10, PROTOCOL_VERSION_12};

    /// The ledger rejects duplicates from protocol version 12, where a duplicate is an element with the same identity
    /// as another one: the key and the signature for a verification key witness, the address root alone for a
    /// bootstrap witness.
    #[test_case(PROTOCOL_VERSION_12, vkey_witnesses(&[(1, 1), (1, 1)]) => matches Err(_) ; "same vkey and signature")]
    #[test_case(PROTOCOL_VERSION_12, vkey_witnesses(&[(1, 1), (1, 2)]) => matches Ok(_)  ; "same vkey, other signature")]
    #[test_case(PROTOCOL_VERSION_12, vkey_witnesses(&[(1, 1), (2, 1)]) => matches Ok(_)  ; "other vkey, same signature")]
    #[test_case(PROTOCOL_VERSION_10, vkey_witnesses(&[(1, 1), (1, 1)]) => matches Ok(_)  ; "duplicates before v12")]
    fn verification_key_witnesses(
        mut version: crate::ProtocolVersion,
        bytes: Vec<u8>,
    ) -> Result<WitnessVec<VerificationKeyWitness>, cbor::decode::Error> {
        cbor::from_cbor_no_leftovers_with(&bytes, &mut version)
    }

    #[test_case(PROTOCOL_VERSION_12, bootstrap_witnesses(&[(1, 1), (1, 1)]) => matches Err(_) ; "same root and signature")]
    #[test_case(PROTOCOL_VERSION_12, bootstrap_witnesses(&[(1, 1), (1, 2)]) => matches Err(_) ; "same root, other signature")]
    #[test_case(PROTOCOL_VERSION_12, bootstrap_witnesses(&[(1, 1), (2, 1)]) => matches Ok(_)  ; "other root")]
    #[test_case(PROTOCOL_VERSION_10, bootstrap_witnesses(&[(1, 1), (1, 2)]) => matches Ok(_)  ; "duplicates before v12")]
    fn bootstrap_witnesses_are_told_apart_by_their_root(
        mut version: crate::ProtocolVersion,
        bytes: Vec<u8>,
    ) -> Result<WitnessVec<BootstrapWitness>, cbor::decode::Error> {
        cbor::from_cbor_no_leftovers_with(&bytes, &mut version)
    }

    /// Two encodings of one script have two hashes, so they are two elements.
    #[test_case(PROTOCOL_VERSION_12, vec![0x82, 0x82, 0x01, 0x80, 0x82, 0x02, 0x80] => matches Ok(_)  ; "two scripts")]
    #[test_case(PROTOCOL_VERSION_12, vec![0x82, 0x82, 0x01, 0x80, 0x82, 0x01, 0x80] => matches Err(_) ; "same bytes twice")]
    #[test_case(PROTOCOL_VERSION_12, vec![0x82, 0x82, 0x01, 0x80, 0x82, 0x01, 0x9f, 0xff] => matches Ok(_) ; "same tree, other bytes")]
    fn native_scripts_are_told_apart_by_their_bytes(
        mut version: crate::ProtocolVersion,
        bytes: Vec<u8>,
    ) -> Result<WitnessVec<NativeScript>, cbor::decode::Error> {
        cbor::from_cbor_no_leftovers_with(&bytes, &mut version)
    }

    // HELPERS

    /// An array of `[vkey, signature]` witnesses, each filled with the given byte.
    fn vkey_witnesses(witnesses: &[(u8, u8)]) -> Vec<u8> {
        array(witnesses, |(key, signature)| {
            [vec![0x82, 0x58, 32], vec![*key; 32], vec![0x58, 64], vec![*signature; 64]].concat()
        })
    }

    /// An array of `[vkey, signature, chain code, attributes]` witnesses. The key gives the root.
    fn bootstrap_witnesses(witnesses: &[(u8, u8)]) -> Vec<u8> {
        array(witnesses, |(key, signature)| {
            [
                vec![0x84, 0x58, 32],
                vec![*key; 32],
                vec![0x58, 64],
                vec![*signature; 64],
                vec![0x58, 32],
                vec![0; 32],
                vec![0x41, 0xa0],
            ]
            .concat()
        })
    }

    fn array<T>(items: &[T], encode: impl Fn(&T) -> Vec<u8>) -> Vec<u8> {
        let mut bytes = vec![0x80 + items.len() as u8];
        for item in items {
            bytes.extend(encode(item));
        }
        bytes
    }
}
