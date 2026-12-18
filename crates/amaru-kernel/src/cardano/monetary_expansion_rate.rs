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

use std::fmt;

#[cfg(any(test, feature = "test-utils"))]
use proptest::prelude::{Arbitrary, BoxedStrategy, Strategy, any};

use crate::{RationalNumber, UnitRationalNumber, cbor, cbor::EncoderExt};

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(transparent)]
#[repr(transparent)]
pub struct MonetaryExpansionRate(UnitRationalNumber);

impl MonetaryExpansionRate {
    pub fn new(numerator: u64, denominator: u64) -> Result<Self, String> {
        UnitRationalNumber::new(numerator, denominator).map(Self)
    }

    pub fn as_ratio(&self) -> &RationalNumber {
        self.0.as_ratio()
    }

    pub fn numerator(&self) -> u64 {
        self.0.numerator()
    }

    pub fn denominator(&self) -> u64 {
        self.0.denominator()
    }
}

impl fmt::Display for MonetaryExpansionRate {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(f)
    }
}

impl cbor::Encode<cbor::Storage> for MonetaryExpansionRate {
    fn encode<W: cbor::encode::Write>(
        &self,
        e: &mut cbor::Encoder<W>,
        storage: &mut cbor::Storage,
    ) -> Result<(), cbor::encode::Error<W::Error>> {
        e.encode_stored(self.0, storage)?.ok()
    }
}

/// This data type requires a [DecodingContext](crate::cbor::HasDecodingContext):
/// - To decode data given a protocol version: as the monetary expansion rate in a parameter update.
/// - To decode data stored in the database: as part of the current protocol parameters.
impl<'b, C: cbor::HasDecodingContext> cbor::decode::Decode<'b, C> for MonetaryExpansionRate {
    fn decode(d: &mut cbor::Decoder<'b>, ctx: &mut C) -> Result<Self, cbor::decode::Error> {
        Ok(Self(d.decode_with(ctx)?))
    }
}

impl From<MonetaryExpansionRate> for UnitRationalNumber {
    fn from(rate: MonetaryExpansionRate) -> Self {
        rate.0
    }
}

impl From<UnitRationalNumber> for MonetaryExpansionRate {
    fn from(rate: UnitRationalNumber) -> Self {
        Self(rate)
    }
}

impl From<MonetaryExpansionRate> for RationalNumber {
    fn from(rate: MonetaryExpansionRate) -> Self {
        rate.0.into()
    }
}

impl TryFrom<RationalNumber> for MonetaryExpansionRate {
    type Error = String;

    fn try_from(rate: RationalNumber) -> Result<Self, Self::Error> {
        Ok(Self(rate.try_into()?))
    }
}

#[cfg(any(test, feature = "test-utils"))]
impl Arbitrary for MonetaryExpansionRate {
    type Parameters = ();
    type Strategy = BoxedStrategy<Self>;

    fn arbitrary_with(_: Self::Parameters) -> Self::Strategy {
        any::<UnitRationalNumber>().prop_map(Self).boxed()
    }
}
