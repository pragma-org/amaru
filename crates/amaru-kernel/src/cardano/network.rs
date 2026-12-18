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
use proptest::prelude::{Arbitrary, BoxedStrategy, Just, Strategy, prop_oneof};

use crate::cbor;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, std::hash::Hash, serde::Serialize, serde::Deserialize)]
#[cfg_attr(any(test, feature = "test-utils"), derive(cbor::Encode), cbor(index_only))]
pub enum Network {
    #[cfg_attr(any(test, feature = "test-utils"), n(0))]
    Testnet,
    #[cfg_attr(any(test, feature = "test-utils"), n(1))]
    Mainnet,
}

impl<'b, C> cbor::Decode<'b, C> for Network {
    fn decode(d: &mut cbor::Decoder<'b>, _ctx: &mut C) -> Result<Self, cbor::decode::Error> {
        let position = d.position();
        let id = d.u32()?;
        u8::try_from(id)
            .ok()
            .and_then(|id| Self::try_from(id).ok())
            .ok_or_else(|| cbor::decode::Error::unknown_variant(id).at(position))
    }
}

impl fmt::Display for Network {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{}",
            match self {
                Self::Testnet => "testnet",
                Self::Mainnet => "mainnet",
            }
        )
    }
}

impl From<Network> for u8 {
    fn from(network: Network) -> u8 {
        match network {
            Network::Testnet => 0,
            Network::Mainnet => 1,
        }
    }
}

impl TryFrom<u8> for Network {
    type Error = ();

    fn try_from(i: u8) -> Result<Self, Self::Error> {
        match i {
            0 => Ok(Self::Testnet),
            1 => Ok(Self::Mainnet),
            _ => Err(()),
        }
    }
}

#[cfg(any(test, feature = "test-utils"))]
impl Arbitrary for Network {
    type Parameters = ();
    type Strategy = BoxedStrategy<Self>;

    fn arbitrary_with(_: Self::Parameters) -> Self::Strategy {
        prop_oneof![Just(Network::Testnet), Just(Network::Mainnet)].boxed()
    }
}
