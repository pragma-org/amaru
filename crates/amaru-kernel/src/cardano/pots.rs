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

//! This modules captures protocol-wide value pots such as treasury and reserves accounts.

#[cfg(any(test, feature = "test-utils"))]
use proptest::prelude::{Arbitrary, BoxedStrategy, Strategy, any};

use crate::{
    Lovelace, cbor,
    cbor::{DecoderExt, EncoderExt},
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
pub struct Pots {
    #[serde(default)]
    pub treasury: Lovelace,
    #[serde(default)]
    pub reserves: Lovelace,
    #[serde(default)]
    pub fees: Lovelace,
    #[serde(default)]
    pub donations: Lovelace,
}

impl Pots {
    pub fn with_treasury(mut self, treasury: Lovelace) -> Self {
        self.treasury = treasury;
        self
    }

    pub fn with_reserves(mut self, reserves: Lovelace) -> Self {
        self.reserves = reserves;
        self
    }

    pub fn with_fees(mut self, fees: Lovelace) -> Self {
        self.fees = fees;
        self
    }

    pub fn with_donations(mut self, donations: Lovelace) -> Self {
        self.donations = donations;
        self
    }
}

impl cbor::Encode<cbor::Storage> for Pots {
    fn encode<W: cbor::encode::Write>(
        &self,
        e: &mut cbor::Encoder<W>,
        storage: &mut cbor::Storage,
    ) -> Result<(), cbor::encode::Error<W::Error>> {
        e.array(4)?;
        e.encode_stored(self.treasury, storage)?;
        e.encode_stored(self.reserves, storage)?;
        e.encode_stored(self.fees, storage)?;
        e.encode_stored(self.donations, storage)?;
        Ok(())
    }
}

impl<'a> cbor::Decode<'a, cbor::Storage> for Pots {
    fn decode(d: &mut cbor::Decoder<'a>, storage: &mut cbor::Storage) -> Result<Self, cbor::decode::Error> {
        let _len = d.array()?;
        let treasury = d.decode_stored(storage)?;
        let reserves = d.decode_stored(storage)?;
        let fees = d.decode_stored(storage)?;
        let donations = d.decode_stored(storage)?;
        Ok(Self { treasury, reserves, fees, donations })
    }
}

#[cfg(any(test, feature = "test-utils"))]
impl Arbitrary for Pots {
    type Parameters = ();
    type Strategy = BoxedStrategy<Self>;

    fn arbitrary_with(_: Self::Parameters) -> Self::Strategy {
        any::<(Lovelace, Lovelace, Lovelace, Lovelace)>()
            .prop_map(|(treasury, reserves, fees, donations)| Pots { treasury, reserves, fees, donations })
            .boxed()
    }
}
