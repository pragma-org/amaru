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

use crate::{ProtocolVersion, cbor, cbor::DecoderExt};

/// A read-only non-empty vector of unique values, kept in the order they arrived.
#[derive(Debug, PartialEq, Eq, Clone, PartialOrd, serde::Serialize, serde::Deserialize)]
pub struct NonEmptyUniqueVec<T: Eq>(Vec<T>);

impl<T: Eq> TryFrom<Vec<T>> for NonEmptyUniqueVec<T> {
    type Error = IntoNonEmptyUniqueVecError;

    fn try_from(vec: Vec<T>) -> Result<Self, Self::Error> {
        if vec.is_empty() {
            return Err(Self::Error::Empty);
        }

        if has_duplicate(vec.as_slice()) {
            return Err(Self::Error::HasDuplicate);
        }

        Ok(Self(vec))
    }
}

impl<T: Eq> AsRef<[T]> for NonEmptyUniqueVec<T> {
    fn as_ref(&self) -> &[T] {
        self.0.deref()
    }
}

/// Hand out the elements in the order they arrived in. Borrowing iteration goes through the
/// `Deref` to a slice below.
impl<T: Eq> IntoIterator for NonEmptyUniqueVec<T> {
    type Item = T;
    type IntoIter = std::vec::IntoIter<T>;

    fn into_iter(self) -> Self::IntoIter {
        self.0.into_iter()
    }
}

impl<T: Eq> Deref for NonEmptyUniqueVec<T> {
    type Target = [T];

    fn deref(&self) -> &Self::Target {
        self.0.as_slice()
    }
}

/// Omit the optional set tag to keep Plutus script witnesses compact when forging.
impl<T> cbor::Encode<ProtocolVersion> for NonEmptyUniqueVec<T>
where
    T: Eq + cbor::Encode<ProtocolVersion>,
{
    fn encode<W: cbor::encode::Write>(
        &self,
        e: &mut cbor::Encoder<W>,
        version: &mut ProtocolVersion,
    ) -> Result<(), cbor::encode::Error<W::Error>> {
        cbor::encode_variable_length_array(e, self.iter(), version)
    }
}

/// The CBOR conformance suite re-encodes certificate and proposal sets as untagged arrays.
#[cfg(feature = "test-utils")]
impl<T> cbor::Encode<cbor::Storage> for NonEmptyUniqueVec<T>
where
    T: Eq + cbor::Encode<cbor::Storage>,
{
    fn encode<W: cbor::encode::Write>(
        &self,
        e: &mut cbor::Encoder<W>,
        storage: &mut cbor::Storage,
    ) -> Result<(), cbor::encode::Error<W::Error>> {
        cbor::encode_variable_length_array(e, self.iter(), storage)
    }
}

impl<'b, T> cbor::Decode<'b, ProtocolVersion> for NonEmptyUniqueVec<T>
where
    T: Eq + cbor::Decode<'b, ProtocolVersion>,
{
    fn decode(d: &mut cbor::Decoder<'b>, version: &mut ProtocolVersion) -> Result<Self, cbor::decode::Error> {
        if d.datatype()? == cbor::Type::Tag {
            let expected_tag = cbor::TAG_SET_258;
            let found_tag = d.tag()?;
            if found_tag != expected_tag {
                return Err(cbor::decode::Error::tag_mismatch(expected_tag));
            }
        }

        let position = d.position();

        let vec: Vec<T> = d.decode_versioned(version)?;

        Self::try_from(vec).map_err(|e| cbor::decode::Error::message(e).at(position))
    }
}

// ----------------------------------------------------------------------------
// IntoNonEmptyUniqueVecError
// ----------------------------------------------------------------------------

/// Errors that may occur when constructing a NonEmptyUniqueVec.
#[derive(Debug, thiserror::Error)]
pub enum IntoNonEmptyUniqueVecError {
    #[error("empty set when expecting at least one element")]
    Empty,
    #[error("found duplicate elements when converting collection to a set")]
    HasDuplicate,
}

/// Check whether a slice contains duplicates, relying only on the `Eq` instance and allocating
/// nothing. The pairwise scan is O(n²), which suits the short slices this is used on.
pub(crate) fn has_duplicate<T: Eq>(xs: &[T]) -> bool {
    xs.iter().enumerate().any(|(i, x)| xs[i + 1..].contains(x))
}

// ----------------------------------------------------------------------------
// Internals
// ----------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use std::{collections::BTreeSet, ops::Deref};

    use proptest::{collection, prelude::*};
    use test_case::test_case;

    use super::NonEmptyUniqueVec;
    use crate::{BytesExt, ToVersionedCbor};

    #[test]
    fn script_witnesses_stay_untagged() {
        let set = NonEmptyUniqueVec::try_from(vec![2u8, 1]).unwrap();
        assert_eq!(set.encode_versioned(&crate::PROTOCOL_VERSION_11), [0x82, 2, 1]);
        assert_eq!(set.encode_versioned(&crate::protocol_version::PROTOCOL_VERSION_12), [0x82, 2, 1]);
    }

    #[cfg(feature = "test-utils")]
    #[test]
    fn conformance_encoding_keeps_the_set_untagged() {
        use crate::ToStoredCbor;

        let set = NonEmptyUniqueVec::try_from(vec![2u8, 1]).unwrap();
        assert_eq!(set.encode_stored_default(), [0x82, 2, 1]);
    }

    proptest! {
        #[test]
        fn roundtrip_encode_decode(elems in collection::vec(any::<u8>(), 1..100)) {
            let set: Vec<u8> = BTreeSet::from_iter(elems).into_iter().collect();
            let non_empty_set: NonEmptyUniqueVec<u8> = NonEmptyUniqueVec::try_from(set).unwrap();
            assert_eq!(
                non_empty_set.encode_versioned_default().decode_versioned_default_no_leftovers::<NonEmptyUniqueVec<u8>>().unwrap(),
                non_empty_set,
            )
        }
    }

    #[test_case("D901028101", &[1], false; "tagged singleton")]
    #[test_case("8101", &[1], true; "singleton")]
    #[test_case("D901029F010203FF", &[1,2,3], false; "tagged indef array")]
    #[test_case("9F010203FF", &[1,2,3], false; "indef array")]
    #[test_case("D9010283040102", &[4, 1, 2], false; "tagged def array")]
    #[test_case("83040102", &[4, 1, 2], true; "def array")]
    fn from_cbor_success(s: &str, expected: &[u8], expected_roundtrip: bool) {
        let original_bytes = hex::decode(s).unwrap();
        match original_bytes.decode_versioned_default_no_leftovers::<NonEmptyUniqueVec<u8>>() {
            Ok(set) => {
                assert_eq!(set.deref(), expected);
                let bytes = set.encode_versioned_default();
                assert_eq!(
                    bytes == original_bytes,
                    expected_roundtrip,
                    "bytes={}, original_bytes={s}, expected_roundtrip={expected_roundtrip}",
                    hex::encode(&bytes),
                );
            }
            Err(err) => panic!("{err}"),
        }
    }

    #[test_case("D9010280"; "empty tagged set")]
    #[test_case("D901028401010203"; "tagged with duplicates")]
    #[test_case("80"; "empty set")]
    #[test_case("83010201"; "with duplicates")]
    #[test_case("D90102A10102"; "not an array")]
    #[test_case("D9010282010203"; "leftovers")]
    #[test_case("D81B8101"; "unknown tag")]
    fn from_cbor_failures(s: &str) {
        assert!(matches!(
            hex::decode(s).unwrap().decode_versioned_default_no_leftovers::<NonEmptyUniqueVec<u8>>(),
            Err(..),
        ));
    }
}
