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

use std::{fmt, str::FromStr};

#[cfg(any(test, feature = "test-utils"))]
use proptest::{
    prelude::{Arbitrary, BoxedStrategy, Strategy},
    sample::select,
};

use crate::{PROTOCOL_VERSION_11, ProtocolVersion, cbor, protocol_version};

#[derive(Debug, PartialEq, Eq, Clone, Copy, PartialOrd, Ord, Hash)]
#[repr(u8)]
pub enum EraName {
    Byron = 1,
    Shelley = 2,
    Allegra = 3,
    Mary = 4,
    Alonzo = 5,
    Babbage = 6,
    Conway = 7,
    Dijkstra = 8,
}

pub const ERA_NAMES: [EraName; 8] = [
    EraName::Byron,
    EraName::Shelley,
    EraName::Allegra,
    EraName::Mary,
    EraName::Alonzo,
    EraName::Babbage,
    EraName::Conway,
    EraName::Dijkstra,
];

const ERA_STRINGS: [&str; 8] = ["Byron", "Shelley", "Allegra", "Mary", "Alonzo", "Babbage", "Conway", "Dijkstra"];

impl EraName {
    pub const fn is_tagged_on_network(self) -> bool {
        !matches!(self, EraName::Byron)
    }

    /// Only eras supported for block and header decoding have a protocol version here.
    pub const fn supported_protocol_version(self) -> Option<ProtocolVersion> {
        match self {
            Self::Conway => Some(PROTOCOL_VERSION_11),
            Self::Dijkstra => Some(protocol_version::PROTOCOL_VERSION_12),
            Self::Byron | Self::Shelley | Self::Allegra | Self::Mary | Self::Alonzo | Self::Babbage => None,
        }
    }

    /// Snapshots use the first protocol version of their era, regardless of the active version.
    pub const fn snapshot_protocol_version(self) -> Result<ProtocolVersion, EraNameError> {
        match self {
            Self::Conway => Ok(protocol_version::PROTOCOL_VERSION_9),
            Self::Dijkstra => Ok(protocol_version::PROTOCOL_VERSION_12),
            Self::Byron | Self::Shelley | Self::Allegra | Self::Mary | Self::Alonzo | Self::Babbage => {
                Err(EraNameError::UnsupportedSnapshotEra(self))
            }
        }
    }

    /// Transaction tags identify an era, so use its highest protocol version for decoding.
    /// The transaction submission protocol separately checks which era tags it accepts.
    pub const fn transaction_protocol_version(self) -> ProtocolVersion {
        match self {
            Self::Byron => protocol_version::PROTOCOL_VERSION_1,
            Self::Shelley => protocol_version::PROTOCOL_VERSION_2,
            Self::Allegra => protocol_version::PROTOCOL_VERSION_3,
            Self::Mary => protocol_version::PROTOCOL_VERSION_4,
            Self::Alonzo => protocol_version::PROTOCOL_VERSION_6,
            Self::Babbage => protocol_version::PROTOCOL_VERSION_8,
            Self::Conway => PROTOCOL_VERSION_11,
            Self::Dijkstra => protocol_version::PROTOCOL_VERSION_12,
        }
    }

    pub const fn as_str(self) -> &'static str {
        ERA_STRINGS[self as usize - 1]
    }

    pub const fn header_variant(self) -> u8 {
        (self as u8) - 1
    }

    pub const fn from_header_variant(variant: u8) -> Result<EraName, EraNameError> {
        // see https://github.com/IntersectMBO/ouroboros-consensus/blob/bf6ade5fea033dc5d38a02a22d2370fcbc18a3fe/ouroboros-consensus-cardano/cddl/base.cddl
        // in conjunction with
        // https://github.com/IntersectMBO/ouroboros-consensus/blob/bf6ade5fea033dc5d38a02a22d2370fcbc18a3fe/ouroboros-consensus-cardano/cddl/node-to-node/chainsync/header.cddl
        match variant {
            0 => Ok(EraName::Byron),
            1 => Ok(EraName::Shelley),
            2 => Ok(EraName::Allegra),
            3 => Ok(EraName::Mary),
            4 => Ok(EraName::Alonzo),
            5 => Ok(EraName::Babbage),
            6 => Ok(EraName::Conway),
            7 => Ok(EraName::Dijkstra),
            _ => Err(EraNameError::InvalidEraTag(variant)),
        }
    }
}

impl fmt::Display for EraName {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{:?}", self)
    }
}

impl FromStr for EraName {
    type Err = EraNameError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        let (_, era_name) = ERA_STRINGS
            .into_iter()
            .zip(ERA_NAMES)
            .find(|(era_str, _)| era_str == &s)
            .ok_or(EraNameError::InvalidEraName(s.to_string()))?;
        Ok(era_name)
    }
}

impl From<EraName> for u8 {
    fn from(value: EraName) -> Self {
        value as u8
    }
}

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum EraNameError {
    #[error("Invalid era name: {0}")]
    InvalidEraName(String),
    #[error("Invalid era tag: {0}")]
    InvalidEraTag(u8),
    #[error("unsupported snapshot era: {0}")]
    UnsupportedSnapshotEra(EraName),
}

impl TryFrom<u8> for EraName {
    type Error = EraNameError;

    fn try_from(value: u8) -> Result<Self, Self::Error> {
        let ix = value as usize;
        if ix == 0 || ix > ERA_NAMES.len() {
            return Err(EraNameError::InvalidEraTag(value));
        }
        Ok(ERA_NAMES[ix - 1])
    }
}

impl<'de> serde::Deserialize<'de> for EraName {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        if deserializer.is_human_readable() {
            let s = String::deserialize(deserializer)?;
            Self::from_str(&s).map_err(serde::de::Error::custom)
        } else {
            let value = u8::deserialize(deserializer)?;
            Self::try_from(value).map_err(serde::de::Error::custom)
        }
    }
}

impl serde::Serialize for EraName {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: serde::Serializer,
    {
        if serializer.is_human_readable() {
            serializer.serialize_str(self.as_str())
        } else {
            serializer.serialize_u8(*self as u8)
        }
    }
}

impl<C> cbor::Encode<C> for EraName {
    fn encode<W: cbor::encode::Write>(
        &self,
        e: &mut cbor::Encoder<W>,
        _ctx: &mut C,
    ) -> Result<(), cbor::encode::Error<W::Error>> {
        e.u8(*self as u8)?;
        Ok(())
    }
}

impl<'b, C> cbor::Decode<'b, C> for EraName {
    fn decode(d: &mut cbor::Decoder<'b>, _ctx: &mut C) -> Result<Self, cbor::decode::Error> {
        let value = d.u8()?;
        EraName::try_from(value).map_err(cbor::decode::Error::message)
    }
}

#[cfg(any(test, feature = "test-utils"))]
impl Arbitrary for EraName {
    type Parameters = ();
    type Strategy = BoxedStrategy<Self>;

    fn arbitrary_with(_: Self::Parameters) -> Self::Strategy {
        select(&ERA_NAMES).boxed()
    }
}

#[cfg(test)]
mod tests {
    use std::str::FromStr;

    use proptest::prelude::*;

    use super::*;
    use crate::{BytesExt, ToCbor};

    proptest! {
        #[test]
        fn era_name_string_roundtrip(era_name in any::<EraName>()) {
            let string = format!("{}", era_name);
            assert_eq!(EraName::from_str(&string), Ok(era_name));
        }

        #[test]
        fn era_name_debug_roundtrip(era_name in any::<EraName>()) {
            let string = format!("{:?}", era_name);
            assert_eq!(EraName::from_str(&string), Ok(era_name));
        }

        #[test]
        fn era_name_encode_decode_roundtrip(era_name in any::<EraName>()) {
            let buffer = era_name.encode();
            let decoded: EraName = buffer.decode_no_leftovers().unwrap();
            assert_eq!(era_name, decoded);
        }

        #[test]
        fn era_name_serde_string_roundtrip(era_name in any::<EraName>()) {
            let string = serde_json::to_string(&era_name).unwrap();
            let decoded: EraName = serde_json::from_str(&string).unwrap();
            assert_eq!(era_name, decoded);
        }

        #[test]
        fn era_name_serde_binary_roundtrip(era_name in any::<EraName>()) {
            let bytes = cbor4ii::serde::to_vec(Vec::new(), &era_name).unwrap();
            let decoded: EraName = cbor4ii::serde::from_slice(&bytes).unwrap();
            assert_eq!(era_name, decoded);
        }
    }

    #[test]
    fn cbor_encoding() {
        let cbor = ERA_NAMES.encode();
        assert_eq!(cbor, &[0x88, 0x01, 0x02, 0x03, 0x04, 0x05, 0x06, 0x07, 0x08]);
    }

    #[test]
    fn serde_string_encoding() {
        let string = serde_json::to_string(&ERA_NAMES).unwrap();
        assert_eq!(string, r#"["Byron","Shelley","Allegra","Mary","Alonzo","Babbage","Conway","Dijkstra"]"#);
    }

    #[test]
    fn serde_binary_encoding() {
        let bytes = cbor4ii::serde::to_vec(Vec::new(), &ERA_NAMES).unwrap();
        assert_eq!(bytes, &[0x88, 0x01, 0x02, 0x03, 0x04, 0x05, 0x06, 0x07, 0x08]);
    }
}
