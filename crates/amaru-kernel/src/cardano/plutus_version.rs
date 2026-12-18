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

#[cfg(feature = "test-utils")]
use crate::cbor;
use crate::{ProtocolVersion, protocol_version};

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, serde::Serialize, serde::Deserialize)]
#[repr(u8)]
pub enum PlutusVersion {
    V1 = 1,
    V2 = 2,
    #[default]
    V3 = 3,
}

#[cfg(feature = "test-utils")]
impl<'b, C> cbor::Decode<'b, C> for PlutusVersion {
    fn decode(d: &mut cbor::Decoder<'b>, _ctx: &mut C) -> Result<Self, cbor::decode::Error> {
        let position = d.position();
        match d.u32()? {
            0 => Ok(Self::V1),
            1 => Ok(Self::V2),
            2 => Ok(Self::V3),
            id => Err(cbor::decode::Error::unknown_variant(id).at(position)),
        }
    }
}

#[cfg(feature = "test-utils")]
impl<C> cbor::Encode<C> for PlutusVersion {
    fn encode<W: cbor::encode::Write>(
        &self,
        e: &mut cbor::Encoder<W>,
        _ctx: &mut C,
    ) -> Result<(), cbor::encode::Error<W::Error>> {
        let id = match self {
            Self::V1 => 0,
            Self::V2 => 1,
            Self::V3 => 2,
        };
        e.u8(id)?.ok()
    }
}

impl fmt::Display for PlutusVersion {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::V1 => "V1",
            Self::V2 => "V2",
            Self::V3 => "V3",
        })
    }
}

// TODO: Unify with amaru-plutus::plutus_data::{IsKnownPlutusVersion} #[doc(hidden)]
#[doc(hidden)]
pub struct KnownPlutusVersion<const V: usize>;

/// A trait to restrict generic parameter `V` on `ToPlutusData` instances
/// to versions we know about.
pub trait IsKnownPlutusVersion {}

/// Turn a type-level Plutus version back to a value-level version.
pub fn reify_plutus_version<const V: usize>() -> Option<PlutusVersion> {
    match V {
        1 => Some(PlutusVersion::V1),
        2 => Some(PlutusVersion::V2),
        3 => Some(PlutusVersion::V3),
        _ => None,
    }
}

/// Plutus Version 1
pub const PLUTUS_V1: KnownPlutusVersion<1> = KnownPlutusVersion;
impl IsKnownPlutusVersion for KnownPlutusVersion<1> {}

/// Plutus Version 2
pub const PLUTUS_V2: KnownPlutusVersion<2> = KnownPlutusVersion;
impl IsKnownPlutusVersion for KnownPlutusVersion<2> {}

/// Plutus Version 3
pub const PLUTUS_V3: KnownPlutusVersion<3> = KnownPlutusVersion;
impl IsKnownPlutusVersion for KnownPlutusVersion<3> {}

impl PlutusVersion {
    pub fn introduced_in(&self) -> ProtocolVersion {
        match self {
            Self::V1 => protocol_version::PROTOCOL_VERSION_5,
            Self::V2 => protocol_version::PROTOCOL_VERSION_7,
            Self::V3 => protocol_version::PROTOCOL_VERSION_9,
        }
    }
}
