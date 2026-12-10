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

use std::{fmt, fmt::Debug, str::FromStr};

#[cfg(any(test, feature = "test-utils"))]
use proptest::prelude::{Arbitrary, BoxedStrategy, Strategy, any};

use crate::cbor;

pub const PROTOCOL_VERSION_5: ProtocolVersion = ProtocolVersion::new(5, 0);

pub const PROTOCOL_VERSION_6: ProtocolVersion = ProtocolVersion::new(6, 0);

pub const PROTOCOL_VERSION_7: ProtocolVersion = ProtocolVersion::new(7, 0);

pub const PROTOCOL_VERSION_8: ProtocolVersion = ProtocolVersion::new(8, 0);

pub const PROTOCOL_VERSION_9: ProtocolVersion = ProtocolVersion::new(9, 0);

pub const PROTOCOL_VERSION_10: ProtocolVersion = ProtocolVersion::new(10, 0);

pub const PROTOCOL_VERSION_11: ProtocolVersion = ProtocolVersion::new(11, 0);

pub const PROTOCOL_VERSION_12: ProtocolVersion = ProtocolVersion::new(12, 0);

pub const PROTOCOL_VERSION_13: ProtocolVersion = ProtocolVersion::new(13, 0);

pub const DEFAULT: ProtocolVersion = PROTOCOL_VERSION_11;

pub const MINIMUM_SUPPORTED: ProtocolVersion = PROTOCOL_VERSION_10;

/// A Cardano protocol version, as committed in block headers and in protocol parameters.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, serde::Serialize, serde::Deserialize)]
pub struct ProtocolVersion {
    major: MajorProtocolVersion,
    minor: u32,
}

impl Default for ProtocolVersion {
    fn default() -> Self {
        DEFAULT
    }
}

impl Debug for ProtocolVersion {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "({}, {})", self.major, self.minor)
    }
}

impl ProtocolVersion {
    pub const fn new(major: u32, minor: u32) -> Self {
        Self { major: MajorProtocolVersion::new(major), minor }
    }

    pub const fn major(&self) -> u32 {
        self.major.get()
    }

    pub const fn minor(&self) -> u32 {
        self.minor
    }

    pub fn can_follow(&self, other: ProtocolVersion) -> bool {
        (self.major() == other.major() + 1 && self.minor == 0)
            || (self.major() == other.major() && self.minor == other.minor() + 1)
    }
}

#[cfg(any(test, feature = "test-utils"))]
impl Arbitrary for ProtocolVersion {
    type Parameters = ();
    type Strategy = BoxedStrategy<Self>;

    fn arbitrary_with(_: Self::Parameters) -> Self::Strategy {
        (0..=DEFAULT.major() + 1, any::<u32>()).prop_map(|(major, minor)| ProtocolVersion::new(major, minor)).boxed()
    }
}

impl fmt::Display for ProtocolVersion {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}.{}", self.major, self.minor)
    }
}

impl FromStr for ProtocolVersion {
    type Err = String;
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match &s.split(".").collect::<Vec<_>>()[..] {
            [major, minor] => {
                let major = major.parse::<u32>().map_err(|e| e.to_string())?;
                let minor = minor.parse::<u32>().map_err(|e| e.to_string())?;
                Ok(Self::new(major, minor))
            }
            _ => Err(s.to_string()),
        }
    }
}

impl<C> cbor::Encode<C> for ProtocolVersion {
    fn encode<W: cbor::encode::Write>(
        &self,
        e: &mut cbor::Encoder<W>,
        _ctx: &mut C,
    ) -> Result<(), cbor::encode::Error<W::Error>> {
        e.array(2)?;
        e.u32(self.major())?;
        e.u32(self.minor)?;
        Ok(())
    }
}

impl<'b, C: cbor::HasProtocolVersion> cbor::Decode<'b, C> for ProtocolVersion {
    fn decode(d: &mut cbor::Decoder<'b>, ctx: &mut C) -> Result<Self, cbor::decode::Error> {
        cbor::heterogeneous_array(d, |d, assert_len| {
            assert_len(2)?;
            let major = d.decode_with(ctx)?;
            let minor = d.u32()?;
            Ok(Self { major, minor })
        })
    }
}

#[derive(
    Debug,
    Clone,
    Copy,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Hash,
    serde::Serialize,
    serde::Deserialize
)]
#[repr(transparent)]
pub struct MajorProtocolVersion(u32);

impl MajorProtocolVersion {
    pub const fn new(major: u32) -> Self {
        Self(major)
    }

    pub const fn get(&self) -> u32 {
        self.0
    }
}

impl fmt::Display for MajorProtocolVersion {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.0)
    }
}

impl<C> cbor::Encode<C> for MajorProtocolVersion {
    fn encode<W: cbor::encode::Write>(
        &self,
        e: &mut cbor::Encoder<W>,
        _ctx: &mut C,
    ) -> Result<(), cbor::encode::Error<W::Error>> {
        e.u32(self.0)?;
        Ok(())
    }
}

impl<'b, C: cbor::HasProtocolVersion> cbor::Decode<'b, C> for MajorProtocolVersion {
    fn decode(d: &mut cbor::Decoder<'b>, ctx: &mut C) -> Result<Self, cbor::decode::Error> {
        let major = d.u32()?;
        if major > ctx.protocol_version().major() + 1 {
            return Err(cbor::decode::Error::message("invalid protocol version's major: too high"));
        }
        Ok(Self(major))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("protocol version {}.{} is too old; minimum supported version is {}.{}", snapshot_version.major(), snapshot_version.minor(), minimum_version.major(), minimum_version.minor())]
pub struct ProtocolVersionTooOld {
    pub snapshot_version: ProtocolVersion,
    pub minimum_version: ProtocolVersion,
}

pub fn validate(version: ProtocolVersion, minimum: ProtocolVersion) -> Result<(), ProtocolVersionTooOld> {
    if version < minimum {
        return Err(ProtocolVersionTooOld { snapshot_version: version, minimum_version: minimum });
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use test_case::test_case;

    use super::ProtocolVersion;
    use crate::{
        cbor,
        protocol_version::{PROTOCOL_VERSION_11, PROTOCOL_VERSION_12},
    };

    /// The major version goes up to 12 in the CDDL of the Conway era, and up to 13 from protocol version 12.
    #[test_case(12, PROTOCOL_VERSION_11 => true  ; "12 before v12")]
    #[test_case(13, PROTOCOL_VERSION_11 => false ; "13 before v12")]
    #[test_case(13, PROTOCOL_VERSION_12 => true  ; "13 from v12")]
    #[test_case(14, PROTOCOL_VERSION_12 => false ; "14 from v12")]
    fn the_highest_major_version_depends_on_the_protocol_version(major: u32, mut version: ProtocolVersion) -> bool {
        let mut bytes = vec![0x82];
        cbor::Encoder::new(&mut bytes).u32(major).unwrap().u8(0).unwrap();
        cbor::from_cbor_no_leftovers_with::<_, ProtocolVersion>(&bytes, &mut version).is_ok()
    }

    #[test_case(ProtocolVersion::new(10, 2), ProtocolVersion::new(11, 0) => true; "next major version")]
    #[test_case(ProtocolVersion::new(10, 2), ProtocolVersion::new(10, 3) => true; "next minor version")]
    #[test_case(ProtocolVersion::new(10, 2), ProtocolVersion::new(10, 2) => false; "same version")]
    #[test_case(ProtocolVersion::new(10, 2), ProtocolVersion::new(11, 1) => false; "next major version with nonzero minor")]
    #[test_case(ProtocolVersion::new(10, 2), ProtocolVersion::new(12, 0) => false; "skipped major version")]
    #[test_case(ProtocolVersion::new(10, 2), ProtocolVersion::new(10, 4) => false; "skipped minor version")]
    #[test_case(ProtocolVersion::new(10, 2), ProtocolVersion::new(9, 0) => false; "older version")]
    fn can_follow(current: ProtocolVersion, new: ProtocolVersion) -> bool {
        new.can_follow(current)
    }
}
