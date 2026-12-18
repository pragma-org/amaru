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

use crate::{ProtocolVersion, VecSet, cbor, cbor::EncoderExt};

/// A [`VecSet`] holding at least one element.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, serde::Serialize, serde::Deserialize)]
#[serde(try_from = "Vec<T>")]
pub struct NonEmptyVecSet<T: Ord>(VecSet<T>);

impl<T: Ord> TryFrom<Vec<T>> for NonEmptyVecSet<T> {
    type Error = IntoNonEmptyVecSetError;

    fn try_from(vec: Vec<T>) -> Result<Self, Self::Error> {
        if vec.is_empty() {
            return Err(Self::Error::Empty);
        }

        Ok(Self(VecSet::try_from(vec)?))
    }
}

impl<T: Ord> Deref for NonEmptyVecSet<T> {
    type Target = [T];

    fn deref(&self) -> &Self::Target {
        self.0.deref()
    }
}

impl<T: Ord> AsRef<[T]> for NonEmptyVecSet<T> {
    fn as_ref(&self) -> &[T] {
        self.0.as_ref()
    }
}

impl<T> cbor::Encode<cbor::Storage> for NonEmptyVecSet<T>
where
    T: Ord + cbor::Encode<cbor::Storage>,
{
    fn encode<W: cbor::encode::Write>(
        &self,
        e: &mut cbor::Encoder<W>,
        storage: &mut cbor::Storage,
    ) -> Result<(), cbor::encode::Error<W::Error>> {
        e.encode_stored(&self.0, storage)?.ok()
    }
}

#[cfg(test)]
impl<T: Ord + proptest::arbitrary::Arbitrary + 'static> proptest::arbitrary::Arbitrary for NonEmptyVecSet<T> {
    type Parameters = ();
    type Strategy = proptest::strategy::BoxedStrategy<Self>;

    fn arbitrary_with(_: ()) -> Self::Strategy {
        use proptest::prelude::*;

        proptest::collection::btree_set(any::<T>(), 1..12).prop_map(|set| Self(set.into())).boxed()
    }
}

impl<'b, T: Ord + cbor::Decode<'b, ProtocolVersion>> cbor::Decode<'b, ProtocolVersion> for NonEmptyVecSet<T> {
    fn decode(d: &mut cbor::Decoder<'b>, version: &mut ProtocolVersion) -> Result<Self, cbor::decode::Error> {
        Self::decode_set(d, version)
    }
}

#[cfg(any(test, feature = "test-utils"))]
impl<'b, T: Ord + cbor::Decode<'b, cbor::Storage>> cbor::Decode<'b, cbor::Storage> for NonEmptyVecSet<T> {
    fn decode(d: &mut cbor::Decoder<'b>, storage: &mut cbor::Storage) -> Result<Self, cbor::decode::Error> {
        Self::decode_set(d, storage)
    }
}

impl<T: Ord> NonEmptyVecSet<T> {
    fn decode_set<'b, C: cbor::HasDecodingContext>(
        d: &mut cbor::Decoder<'b>,
        ctx: &mut C,
    ) -> Result<Self, cbor::decode::Error>
    where
        T: cbor::Decode<'b, C>,
    {
        let position = d.position();
        let elements: VecSet<T> = d.decode_with(ctx)?;

        if elements.is_empty() {
            return Err(cbor::decode::Error::message(IntoNonEmptyVecSetError::Empty).at(position));
        }

        Ok(Self(elements))
    }
}

// ----------------------------------------------------------------------------
// IntoNonEmptyVecSetError
// ----------------------------------------------------------------------------

#[derive(Debug, thiserror::Error)]
pub enum IntoNonEmptyVecSetError {
    #[error("empty set when expecting at least one element")]
    Empty,
    #[error(transparent)]
    Invalid(#[from] crate::IntoVecSetError),
}

/// Define a newtype over a [`NonEmptyVecSet`], for a field the ledger holds in a non-empty `Set`.
macro_rules! non_empty_vec_set {
    ($(#[$doc:meta])* $name:ident($element:ty)) => {
        $(#[$doc])*
        #[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
        pub struct $name($crate::NonEmptyVecSet<$element>);

        impl std::ops::Deref for $name {
            type Target = [$element];

            fn deref(&self) -> &Self::Target {
                self.0.as_ref()
            }
        }

        impl<'b> $crate::cbor::Decode<'b, $crate::ProtocolVersion> for $name {
            fn decode(
                d: &mut $crate::cbor::Decoder<'b>,
                version: &mut $crate::ProtocolVersion,
            ) -> Result<Self, $crate::cbor::decode::Error> {
                use $crate::cbor::DecoderExt;
                d.decode_versioned(version).map(Self)
            }
        }

        #[cfg(test)]
        impl proptest::arbitrary::Arbitrary for $name {
            type Parameters = ();
            type Strategy = proptest::strategy::BoxedStrategy<Self>;

            fn arbitrary_with(_: ()) -> Self::Strategy {
                use proptest::prelude::*;

                any::<$crate::NonEmptyVecSet<$element>>().prop_map(Self).boxed()
            }
        }

        impl $crate::cbor::Encode<$crate::cbor::Storage> for $name {
            fn encode<W: $crate::cbor::encode::Write>(
                &self,
                e: &mut $crate::cbor::Encoder<W>,
                storage: &mut $crate::cbor::Storage,
            ) -> Result<(), $crate::cbor::encode::Error<W::Error>> {
                use $crate::cbor::EncoderExt;
                e.encode_stored(&self.0, storage)?.ok()
            }
        }
    };
}

pub(crate) use non_empty_vec_set;

#[cfg(test)]
mod tests {
    use test_case::test_case;

    use super::NonEmptyVecSet;
    use crate::{BytesExt, ToStoredCbor};

    /// Storage keeps the elements in ascending order without a set tag.
    #[test_case("83030102"; "out of order")]
    #[test_case("9f030102ff"; "indefinite-length")]
    #[test_case("d9010283010203"; "already tagged and ordered")]
    fn re_encodes_as_an_ascending_compact_set(input: &str) {
        let set: NonEmptyVecSet<u8> = hex::decode(input).unwrap().decode_versioned_default_no_leftovers().unwrap();

        assert_eq!(hex::encode(set.encode_stored_default()), "83010203");
    }

    #[test_case("80"; "the empty array")]
    #[test_case("d9010280"; "the empty tagged set")]
    #[test_case("830101"; "a repeated element")]
    fn rejects(input: &str) {
        assert!(hex::decode(input).unwrap().decode_versioned_default_no_leftovers::<NonEmptyVecSet<u8>>().is_err());
    }
}
