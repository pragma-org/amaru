// Copyright 2025 PRAGMA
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

use std::rc::Rc;

#[cfg(any(test, feature = "test-utils"))]
use proptest::{
    option,
    prelude::{Arbitrary, BoxedStrategy, Strategy, any},
};

use crate::{
    ProposalId, ProposalSlim, cbor,
    cbor::{DecoderExt, EncoderExt},
};

pub type ProposalsRoots = GenericProposalsRoots<ProposalId>;

pub type ProposalsRootsRc = GenericProposalsRoots<Rc<ProposalId>>;

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct GenericProposalsRoots<T> {
    pub protocol_parameters: Option<T>,
    pub hard_fork: Option<T>,
    pub constitutional_committee: Option<T>,
    pub constitution: Option<T>,
}

impl<T> Default for GenericProposalsRoots<T> {
    fn default() -> Self {
        Self { protocol_parameters: None, hard_fork: None, constitutional_committee: None, constitution: None }
    }
}

impl<T> GenericProposalsRoots<T> {
    /// The enacted root for the given proposal's purpose, or `None` for orphan proposals (treasury
    /// withdrawals, info actions) that never chain.
    pub fn root_of(&self, kind: impl Into<ProposalSlim>) -> Option<&T> {
        match kind.into() {
            ProposalSlim::ProtocolParameters(..) => self.protocol_parameters.as_ref(),
            ProposalSlim::HardFork(..) => self.hard_fork.as_ref(),
            ProposalSlim::ConstitutionalCommittee => self.constitutional_committee.as_ref(),
            ProposalSlim::Constitution => self.constitution.as_ref(),
            ProposalSlim::Orphan(..) => None,
        }
    }
}

impl<T: Clone> GenericProposalsRoots<Rc<T>> {
    pub fn unwrap_or_clone(self) -> GenericProposalsRoots<T> {
        GenericProposalsRoots {
            protocol_parameters: self.protocol_parameters.map(Rc::unwrap_or_clone),
            hard_fork: self.hard_fork.map(Rc::unwrap_or_clone),
            constitutional_committee: self.constitutional_committee.map(Rc::unwrap_or_clone),
            constitution: self.constitution.map(Rc::unwrap_or_clone),
        }
    }
}

impl<T> From<GenericProposalsRoots<T>> for GenericProposalsRoots<Rc<T>> {
    fn from(roots: GenericProposalsRoots<T>) -> Self {
        Self {
            protocol_parameters: roots.protocol_parameters.map(Rc::new),
            hard_fork: roots.hard_fork.map(Rc::new),
            constitutional_committee: roots.constitutional_committee.map(Rc::new),
            constitution: roots.constitution.map(Rc::new),
        }
    }
}

impl cbor::encode::Encode<cbor::Storage> for GenericProposalsRoots<ProposalId> {
    fn encode<W: cbor::encode::Write>(
        &self,
        e: &mut cbor::Encoder<W>,
        storage: &mut cbor::Storage,
    ) -> Result<(), cbor::encode::Error<W::Error>> {
        e.begin_map()?;
        e.u8(0)?;
        e.encode_stored(self.protocol_parameters.as_ref(), storage)?;
        e.u8(1)?;
        e.encode_stored(self.hard_fork.as_ref(), storage)?;
        e.u8(2)?;
        e.encode_stored(self.constitutional_committee.as_ref(), storage)?;
        e.u8(3)?;
        e.encode_stored(self.constitution.as_ref(), storage)?;
        e.end()?;
        Ok(())
    }
}

impl<'d> cbor::decode::Decode<'d, cbor::Storage> for GenericProposalsRoots<ProposalId> {
    fn decode(d: &mut cbor::Decoder<'d>, storage: &mut cbor::Storage) -> Result<Self, cbor::decode::Error> {
        // NOTE: This type is only ever created by *us*, so it is okay-ish to not check for the map
        // keys values and expect keys in the right order.
        d.map()?;
        d.u8()?;
        let protocol_parameters = d.decode_stored(storage)?;
        d.u8()?;
        let hard_fork = d.decode_stored(storage)?;
        d.u8()?;
        let constitutional_committee = d.decode_stored(storage)?;
        d.u8()?;
        let constitution = d.decode_stored(storage)?;
        d.skip()?;
        Ok(Self { protocol_parameters, hard_fork, constitutional_committee, constitution })
    }
}

#[cfg(any(test, feature = "test-utils"))]
impl<T: Arbitrary + 'static> Arbitrary for GenericProposalsRoots<T>
where
    T::Strategy: 'static,
{
    type Parameters = ();
    type Strategy = BoxedStrategy<Self>;

    fn arbitrary_with(_: Self::Parameters) -> Self::Strategy {
        (option::of(any::<T>()), option::of(any::<T>()), option::of(any::<T>()), option::of(any::<T>()))
            .prop_map(|(protocol_parameters, hard_fork, constitutional_committee, constitution)| {
                GenericProposalsRoots { protocol_parameters, hard_fork, constitutional_committee, constitution }
            })
            .boxed()
    }
}
