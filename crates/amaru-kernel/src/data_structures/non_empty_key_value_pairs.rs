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

use crate::{
    ProtocolVersion, cbor,
    data_structures::key_value_pairs::{decode_entries, has_duplicate},
};

/// A key-value map with at least one key:value element, and no duplicate keys.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, serde::Serialize, serde::Deserialize)]
pub struct NonEmptyKeyValuePairs<K: Eq, V>(Vec<(K, V)>);

impl<K: Eq, V> Default for NonEmptyKeyValuePairs<K, V> {
    fn default() -> Self {
        Self(Vec::new())
    }
}

impl<K: Ord, V> TryFrom<Vec<(K, V)>> for NonEmptyKeyValuePairs<K, V> {
    type Error = IntoNonEmptyKeyValuePairsError;

    fn try_from(vec: Vec<(K, V)>) -> Result<Self, Self::Error> {
        if vec.is_empty() {
            return Err(Self::Error::Empty);
        }

        if has_duplicate(vec.as_slice()) {
            return Err(Self::Error::HasDuplicate);
        }

        Ok(Self(vec))
    }
}

impl<K: Eq, V> Deref for NonEmptyKeyValuePairs<K, V> {
    type Target = [(K, V)];

    fn deref(&self) -> &Self::Target {
        self.0.as_slice()
    }
}

impl<K: Eq, V> AsRef<[(K, V)]> for NonEmptyKeyValuePairs<K, V> {
    fn as_ref(&self) -> &[(K, V)] {
        self.0.deref()
    }
}

impl<K: Eq, V> IntoIterator for NonEmptyKeyValuePairs<K, V> {
    type Item = (K, V);
    type IntoIter = std::vec::IntoIter<Self::Item>;

    fn into_iter(self) -> Self::IntoIter {
        self.0.into_iter()
    }
}

#[cfg(any(test, feature = "test-utils"))]
impl<C, K, V> cbor::encode::Encode<C> for NonEmptyKeyValuePairs<K, V>
where
    K: cbor::Encode<C> + Ord,
    V: cbor::Encode<C>,
{
    fn encode<W: cbor::encode::Write>(
        &self,
        e: &mut cbor::Encoder<W>,
        ctx: &mut C,
    ) -> Result<(), cbor::encode::Error<W::Error>> {
        cbor::encode_variable_length_map(e, self.0.iter().map(|(k, v)| (k, v)), ctx)
    }
}

impl<'b, K, V> cbor::decode::Decode<'b, ProtocolVersion> for NonEmptyKeyValuePairs<K, V>
where
    K: for<'k> cbor::Decode<'k, ProtocolVersion> + Ord,
    V: for<'v> cbor::Decode<'v, ProtocolVersion>,
{
    fn decode(d: &mut cbor::Decoder<'b>, version: &mut ProtocolVersion) -> Result<Self, cbor::decode::Error> {
        let position = d.position();
        let inner = decode_entries(d, version, &IntoNonEmptyKeyValuePairsError::HasDuplicate)?;

        // Ensure non-empty.
        if inner.is_empty() {
            return Err(cbor::decode::Error::message(IntoNonEmptyKeyValuePairsError::Empty).at(position));
        }

        Ok(Self(inner))
    }
}

// ----------------------------------------------------------------------------
// IntoNonEmptyKeyValuePairsError
// ----------------------------------------------------------------------------

#[derive(Debug, thiserror::Error)]
pub enum IntoNonEmptyKeyValuePairsError {
    #[error("empty map when expecting at least one key/value pair")]
    Empty,
    #[error("found duplicate keys when converting collection to a key/value map")]
    HasDuplicate,
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use proptest::{collection, prelude::*};
    use test_case::test_case;

    use super::NonEmptyKeyValuePairs;
    use crate::{BytesExt, ToVersionedCbor};

    proptest! {
        #[test]
        fn roundtrip_encode_decode(elems in collection::vec((any::<u8>(), any::<u8>()), 1..100)) {
            let set: Vec<(u8, u8)> = BTreeMap::from_iter(elems).into_iter().collect();
            let non_empty_map: NonEmptyKeyValuePairs<u8, u8> = NonEmptyKeyValuePairs::try_from(set).unwrap();
            assert_eq!(
                non_empty_map.encode_versioned_default().decode_versioned_default_no_leftovers::<NonEmptyKeyValuePairs<u8, u8>>().unwrap(),
                non_empty_map,
            )
        }
    }

    #[test_case("A1016161", &[(1, "a")], true; "singleton")]
    #[test_case("BF016161026162036161FF", &[(1, "a"), (2, "b"), (3, "a")], false; "indef map")]
    #[test_case("A3046162016163026161", &[(1, "c"), (2, "a"), (4, "b")], false; "def map, keys out of order")]
    fn from_cbor_success(s: &str, expected: &[(u8, &str)], expected_roundtrip: bool) {
        let original_bytes = hex::decode(s).unwrap();
        match original_bytes.decode_versioned_default_no_leftovers::<NonEmptyKeyValuePairs<u8, String>>() {
            Ok(set) => {
                assert_eq!(set.iter().map(|(k, v)| (*k, v.as_str())).collect::<Vec<_>>().as_slice(), expected);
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

    #[test_case("A0"; "empty map")]
    #[test_case("A3010002000100"; "with duplicates")]
    #[test_case("D901028101"; "not an map")]
    #[test_case("A2040001000200"; "leftovers")]
    fn from_cbor_failures(s: &str) {
        assert!(matches!(
            hex::decode(s).unwrap().decode_versioned_default_no_leftovers::<NonEmptyKeyValuePairs<u8, u8>>(),
            Err(..),
        ));
    }
}
