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

use crate::{RationalNumber, cbor};

/// A rational number that is strictly positive.
///
/// The CDDL specification calls it a `positive_interval`: `positive_interval = #6.30([positive_int, positive_int])`,
/// but effectively that type is used as a rational number.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize, cbor::Encode)]
#[serde(try_from = "RationalNumber")]
#[cbor(transparent)]
#[repr(transparent)]
pub struct PositiveRationalNumber(#[n(0)] RationalNumber);

impl PositiveRationalNumber {
    pub fn new(numerator: u64, denominator: u64) -> Result<Self, String> {
        RationalNumber::new(numerator, denominator)?.try_into()
    }

    pub fn numerator(&self) -> u64 {
        self.0.numerator()
    }

    pub fn denominator(&self) -> u64 {
        self.0.denominator()
    }
}

impl fmt::Display for PositiveRationalNumber {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.0)
    }
}

impl<'b, C: cbor::HasProtocolVersion> cbor::decode::Decode<'b, C> for PositiveRationalNumber {
    fn decode(d: &mut cbor::Decoder<'b>, ctx: &mut C) -> Result<Self, cbor::decode::Error> {
        let rational: RationalNumber = d.decode_with(ctx)?;
        rational.try_into().map_err(|e| minicbor::decode::Error::message(&e))
    }
}

impl From<PositiveRationalNumber> for RationalNumber {
    fn from(positive_rational: PositiveRationalNumber) -> Self {
        positive_rational.0
    }
}

impl TryFrom<RationalNumber> for PositiveRationalNumber {
    type Error = String;

    fn try_from(rational: RationalNumber) -> Result<Self, Self::Error> {
        if rational.numerator() == 0 {
            return Err("the rational value must be strictly positive".to_string());
        }
        Ok(PositiveRationalNumber(rational))
    }
}

#[cfg(any(test, feature = "test-utils"))]
impl Arbitrary for PositiveRationalNumber {
    type Parameters = ();
    type Strategy = BoxedStrategy<Self>;

    #[expect(clippy::unwrap_used)]
    fn arbitrary_with(_: Self::Parameters) -> Self::Strategy {
        (1..u64::MAX, any::<u64>())
            .prop_map(|(numerator, denominator)| PositiveRationalNumber::new(numerator, denominator.max(1)).unwrap())
            .boxed()
    }
}
