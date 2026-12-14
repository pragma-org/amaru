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

use std::{fmt, ops::Add};

#[cfg(any(test, feature = "test-utils"))]
use proptest::prelude::{Arbitrary, BoxedStrategy, Strategy};

use crate::{cbor, cbor::EncoderExt};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
pub struct ExUnits {
    pub mem: u64,
    pub steps: u64,
}

impl ExUnits {
    pub const MAX: Self = Self { mem: u64::MAX, steps: u64::MAX };

    pub fn checked_add(self, rhs: &Self) -> Option<Self> {
        let mem = self.mem.checked_add(rhs.mem)?;
        let steps = self.steps.checked_add(rhs.steps)?;
        Some(Self { mem, steps })
    }
}

impl cbor::Encode<cbor::Storage> for ExUnits {
    fn encode<W: cbor::encode::Write>(
        &self,
        e: &mut cbor::Encoder<W>,
        storage: &mut cbor::Storage,
    ) -> Result<(), cbor::encode::Error<W::Error>> {
        e.encode_stored((self.mem, self.steps), storage)?.ok()
    }
}

/// Decoded as a fixed-size record, so indefinite-length encodings are rejected before protocol version V12.
///
/// This data type requires a [DecodingContext](crate::cbor::HasDecodingContext):
/// - To decode data given a protocol version: as the budget in a transaction's redeemer.
/// - To decode data stored in the database: as execution limits in the ledger's protocol parameters.
impl<'b, C: cbor::HasDecodingContext> cbor::Decode<'b, C> for ExUnits {
    fn decode(d: &mut cbor::Decoder<'b>, ctx: &mut C) -> Result<Self, cbor::decode::Error> {
        cbor::heterogeneous_array_v12(d, ctx, 2, |d, ctx| {
            Ok(ExUnits { mem: decode_ex_unit(d, ctx)?, steps: decode_ex_unit(d, ctx)? })
        })
    }
}

/// Decode one execution-unit field.
///
/// The ledger holds these as an unbounded `Natural` but refuses anything above `maxBound :: Int64`
/// at decoding time, at every protocol version, so the same ceiling applies here.
fn decode_ex_unit<C>(d: &mut cbor::Decoder<'_>, ctx: &mut C) -> Result<u64, cbor::decode::Error> {
    let value: u64 = d.decode_with(ctx)?;
    if value > i64::MAX as u64 {
        return Err(cbor::decode::Error::message("execution unit exceeds the maximum of 2^63 - 1"));
    }
    Ok(value)
}

impl Add for &ExUnits {
    type Output = ExUnits;

    /// NOTE: Saturated Addition
    ///
    /// This addition operations satures at `u64::MAX` instead of wrapping.
    ///
    /// This only works in our per-transaction and per-block limit checks so long as both protocol-paramter limits
    /// stay at, or below, `u64::MAX`.
    fn add(self, rhs: Self) -> Self::Output {
        ExUnits { mem: self.mem.saturating_add(rhs.mem), steps: self.steps.saturating_add(rhs.steps) }
    }
}

impl fmt::Display for ExUnits {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{{mem={}, cpu={}}}", self.mem, self.steps)
    }
}

#[cfg(any(test, feature = "test-utils"))]
impl Arbitrary for ExUnits {
    type Parameters = ();
    type Strategy = BoxedStrategy<Self>;

    fn arbitrary_with(_: Self::Parameters) -> Self::Strategy {
        let any_ex_unit = || 0..=i64::MAX as u64;
        (any_ex_unit(), any_ex_unit()).prop_map(|(mem, steps)| ExUnits { mem, steps }).boxed()
    }
}

#[cfg(test)]
mod tests {
    use test_case::test_case;

    use super::*;
    use crate::{BytesExt, protocol_version::PROTOCOL_VERSION_10};

    /// The ledger rejects an execution unit above `maxBound :: Int64` with "values must not exceed
    /// maxBound :: Int64", whichever of the two fields carries it.
    #[test_case(&[0x82, 0x1b, 0x7f, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0x00] => matches Ok(_)  ; "mem at the ceiling")]
    #[test_case(&[0x82, 0x1b, 0x80, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00] => matches Err(_) ; "mem one above the ceiling")]
    #[test_case(&[0x82, 0x00, 0x1b, 0x7f, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff] => matches Ok(_)  ; "steps at the ceiling")]
    #[test_case(&[0x82, 0x00, 0x1b, 0x80, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00] => matches Err(_) ; "steps one above the ceiling")]
    fn decode_rejects_units_above_the_int64_ceiling(bytes: &[u8]) -> Result<ExUnits, cbor::decode::Error> {
        let version = PROTOCOL_VERSION_10;
        bytes.decode_versioned_no_leftovers(&version)
    }

    #[test_case(1, 2, 3 => 6 ; "exact below the ceiling")]
    #[test_case(i64::MAX as u64, i64::MAX as u64, 2 => u64::MAX ; "saturates past 2^64")]
    fn add_three(a: u64, b: u64, c: u64) -> u64 {
        let unit = |n| ExUnits { mem: n, steps: n };
        (&(&unit(a) + &unit(b)) + &unit(c)).mem
    }
}
