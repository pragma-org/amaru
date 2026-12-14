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

use std::{fmt::Debug, ops::Deref};

use crate::{ProtocolVersion, cbor, cbor::DecoderExt};

/// A read-only non-empty vector: an ordered set of values with at least one element.
#[derive(Debug, PartialEq, Eq, Clone, PartialOrd, serde::Serialize, serde::Deserialize)]
pub struct NonEmptyVec<T: Eq>(Vec<T>);

impl<T: Eq> NonEmptyVec<T> {
    pub fn new(head: T, tail: Vec<T>) -> Self {
        let mut elems = Vec::with_capacity(1 + tail.len());
        elems.push(head);
        elems.extend(tail);
        Self(elems)
    }

    pub fn singleton(elem: T) -> Self {
        Self(vec![elem])
    }

    pub fn first(&self) -> &T {
        &self.0[0]
    }

    pub fn last(&self) -> &T {
        &self.0[self.0.len() - 1]
    }

    /// Pop the last element from the NonEmptyVec, returning it and an Option with the remaining
    #[expect(clippy::expect_used)]
    pub fn pop(self) -> (T, Option<NonEmptyVec<T>>) {
        let mut vec = self.0;
        let last = vec.pop().expect("NonEmptyVec must have at least one element");
        if vec.is_empty() { (last, None) } else { (last, Some(NonEmptyVec(vec))) }
    }
}

impl<T: Eq + Debug> TryFrom<Vec<T>> for NonEmptyVec<T> {
    type Error = IntoNonEmptyVecError;

    fn try_from(vec: Vec<T>) -> Result<Self, Self::Error> {
        if vec.is_empty() {
            return Err(Self::Error::Empty);
        }

        Ok(Self(vec))
    }
}

impl<T: Eq> AsRef<[T]> for NonEmptyVec<T> {
    fn as_ref(&self) -> &[T] {
        self.0.deref()
    }
}

impl<T: Eq> Deref for NonEmptyVec<T> {
    type Target = [T];

    fn deref(&self) -> &Self::Target {
        self.0.as_slice()
    }
}

impl<T: Eq> From<NonEmptyVec<T>> for Vec<T> {
    fn from(value: NonEmptyVec<T>) -> Self {
        value.0
    }
}

/// Omit the optional set tag so forging cannot increase the fee for an untagged witness collection.
impl<T: Eq + cbor::Encode<ProtocolVersion>> cbor::Encode<ProtocolVersion> for NonEmptyVec<T> {
    fn encode<W: cbor::encode::Write>(
        &self,
        e: &mut cbor::Encoder<W>,
        version: &mut ProtocolVersion,
    ) -> Result<(), cbor::encode::Error<W::Error>> {
        cbor::encode_variable_length_array(e, self.iter(), version)
    }
}

impl<'b, T> cbor::Decode<'b, ProtocolVersion> for NonEmptyVec<T>
where
    T: Eq + Debug + cbor::Decode<'b, ProtocolVersion>,
{
    fn decode(d: &mut cbor::Decoder<'b>, version: &mut ProtocolVersion) -> Result<Self, cbor::decode::Error> {
        // NOTE: Set tag for non-empty vectors
        //
        // This looks weird, doesn't it? This is because non_empty_vec were meant to be non-empty
        // ordered set; but ... bugs happened. See the note about verification key and bootstrap
        // witnesses on WitnessSet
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
// IntoNonEmptyVecError
// ----------------------------------------------------------------------------

/// Errors that may occur when constructing a NonEmptyVec.
#[derive(Debug, thiserror::Error)]
pub enum IntoNonEmptyVecError {
    #[error("empty set when expecting at least one element")]
    Empty,
}

#[cfg(test)]
mod tests {
    use std::{collections::BTreeSet, ops::Deref};

    use proptest::{collection, prelude::*};
    use test_case::test_case;

    use super::NonEmptyVec;
    use crate::{BytesExt, ToVersionedCbor};

    proptest! {
        #[test]
        fn roundtrip_encode_decode(elems in collection::vec(any::<u8>(), 1..100)) {
            let set: Vec<u8> = BTreeSet::from_iter(elems).into_iter().collect();
            let non_empty_set: NonEmptyVec<u8> = NonEmptyVec::try_from(set).unwrap();
            assert_eq!(
                non_empty_set.encode_versioned_default().decode_versioned_default_no_leftovers::<NonEmptyVec<u8>>().unwrap(),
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
    #[test_case("83010201", &[1, 2, 1], true; "with duplicates")]
    #[test_case("D901028401010203", &[1,1,2,3], false; "tagged with duplicates")]
    fn from_cbor_success(s: &str, expected: &[u8], expected_roundtrip: bool) {
        let original_bytes = hex::decode(s).unwrap();
        match original_bytes.decode_versioned_default_no_leftovers::<NonEmptyVec<u8>>() {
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
    #[test_case("80"; "empty set")]
    #[test_case("D90102A10102"; "not an array")]
    #[test_case("D9010282010203"; "leftovers")]
    #[test_case("D81B8101"; "unknown tag")]
    fn from_cbor_failures(s: &str) {
        assert!(matches!(hex::decode(s).unwrap().decode_versioned_default_no_leftovers::<NonEmptyVec<u8>>(), Err(..),));
    }

    #[test]
    fn non_empty_vec_pop() {
        let vec = NonEmptyVec::try_from(vec![1, 2, 3]).unwrap();
        let (last, remaining) = vec.pop();
        assert_eq!(last, 3);
        let remaining = remaining.expect("should have remaining elements");
        assert_eq!(remaining.deref(), &[1, 2]);

        let vec = NonEmptyVec::try_from(vec![42]).unwrap();
        let (last, remaining) = vec.pop();
        assert_eq!(last, 42);
        assert!(remaining.is_none());
    }
}
