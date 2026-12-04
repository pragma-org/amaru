// Copyright 2024 PRAGMA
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

use std::sync::Arc;

use amaru_kernel::{
    Anchor, Ballot, BallotId, CertificatePointer, CompactMap, CompactSet, ConstitutionalCommitteeMemberStatus,
    Credential, DRep, DRepRegistration, Epoch, Lovelace, MemoizedTransactionOutput, Point, PoolId, PoolParams,
    ProposalId, Slot, TransactionInput, cbor, cbor as minicbor,
};

use crate::{
    context::ProposalState,
    state::{
        GovernanceActivity,
        volatile::{Bind, Empty},
    },
    store::{self, columns::*},
};

mod diff_bind;
pub use diff_bind::{BindError, DiffBind, RegisterError};

mod diff_epoch_reg;
pub use diff_epoch_reg::DiffEpochReg;

mod diff_set;
pub use diff_set::DiffSet;

mod registrations;
pub use registrations::Registrations;

#[cfg(any(test, feature = "test-utils"))]
mod tests {
    pub use super::{diff_bind::any_diff_bind, diff_set::any_diff_set};
}

#[cfg(any(test, feature = "test-utils"))]
pub use tests::*;

// ----------------------------------------------------------------------------------- VolatileFragment

pub type AccountDiff = DiffBind<Credential, (PoolId, CertificatePointer), (DRep, CertificatePointer), Lovelace, 4, 2>;
pub type DRepDiff = DiffBind<Credential, Box<Anchor>, Empty, DRepRegistration, 1, 1>;
pub type CommitteeDiff = DiffBind<Credential, ConstitutionalCommitteeMemberStatus, Epoch, Empty, 1, 1>;
/// Every DRep deregistration, with a storage removal pointer only if the DRep existed at block start.
/// `None` explicitly cancels a registration created within this block.
pub type DRepDeregistrations = CompactMap<Credential, Option<CertificatePointer>, 1>;
pub type Withdrawals = CompactSet<Credential, 4>;
pub type Proposals = CompactMap<ProposalId, Arc<ProposalState>, 1>;
pub type VoteDiff = DiffSet<BallotId, Ballot, 1, 1>;
pub type UtxoDiff = DiffSet<TransactionInput, Arc<MemoizedTransactionOutput>, 64, 128>;

/// Resulting state change coming from processing a block.
#[derive(Debug, Default, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct VolatileFragment {
    pub utxo: UtxoDiff,
    pub pools: DiffEpochReg<PoolId, Arc<(PoolParams, CertificatePointer, Lovelace)>>,
    pub accounts: AccountDiff,
    pub dreps: DRepDiff,
    pub dreps_deregistrations: DRepDeregistrations,
    pub committee: CommitteeDiff,
    pub withdrawals: Withdrawals,
    pub proposals: Proposals,
    pub votes: VoteDiff,
    pub fees: Lovelace,
    pub donations: Lovelace,
    pub governance_activity_reset: Option<GovernanceActivityReset>,
}

impl VolatileFragment {
    pub fn anchor(
        mut self,
        tip: Point,
        issuer: PoolId,
        GovernanceActivity { consecutive_dormant_epochs }: GovernanceActivity,
    ) -> AnchoredVolatileFragment {
        if consecutive_dormant_epochs > 0 && !self.proposals.is_empty() {
            self.governance_activity_reset = Some(GovernanceActivityReset { consecutive_dormant_epochs });
        }
        AnchoredVolatileFragment { anchor: (tip, issuer), fragment: self }
    }
}

// ------------------------------------------------------------------------- GovernanceActivityReset

/// Isomorphic to `GovernanceActivity`, but named differently to avoid conflating the two semantics.
/// One (the `GovernanceActivity`) describes a current value/state, whereas this one describes a command
/// to alter that state or value. The value they carry has different meaning.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Default, cbor::Encode, cbor::Decode, serde::Serialize, serde::Deserialize,
)]
pub struct GovernanceActivityReset {
    #[n(0)]
    pub consecutive_dormant_epochs: u32,
}

// ------------------------------------------------------------------------ AnchoredVolatileFragment

/// A [`VolatileFragment`] anchored to a specific point and block issuer.
#[derive(Debug, Clone)]
pub struct AnchoredVolatileFragment {
    pub anchor: (Point, PoolId),
    pub fragment: VolatileFragment,
}

impl AnchoredVolatileFragment {
    pub fn tip(&self) -> Point {
        self.anchor.0
    }

    pub fn slot(&self) -> Slot {
        self.tip().slot()
    }

    pub fn point(&self) -> Point {
        self.tip()
    }

    #[allow(clippy::type_complexity)]
    pub fn into_store_update(
        self,
    ) -> StoreUpdate<
        impl Iterator<Item = accounts::Key>,
        store::Columns<
            impl Iterator<Item = (utxo::Key, utxo::Value)>,
            impl Iterator<Item = pools::Value>,
            impl Iterator<Item = (accounts::Key, accounts::Value)>,
            impl Iterator<Item = (dreps::Key, dreps::Value)>,
            impl Iterator<Item = (cc_members::Key, cc_members::Value)>,
            impl Iterator<Item = (proposals::Key, proposals::Value)>,
            impl Iterator<Item = (votes::Key, votes::Value)>,
        >,
        store::Columns<
            impl Iterator<Item = utxo::Key>,
            impl Iterator<Item = (pools::Key, Epoch)>,
            impl Iterator<Item = accounts::Key>,
            impl Iterator<Item = (dreps::Key, CertificatePointer)>,
            impl Iterator<Item = cc_members::Key>,
            impl Iterator<Item = ()>,
            impl Iterator<Item = ()>,
        >,
    > {
        let Self {
            fragment:
                VolatileFragment {
                    utxo,
                    pools,
                    accounts,
                    dreps,
                    dreps_deregistrations,
                    committee,
                    withdrawals,
                    proposals,
                    votes,
                    fees,
                    donations,
                    governance_activity_reset,
                },
            anchor: (tip, issuer),
        } = self;

        StoreUpdate {
            point: tip,
            issuer,
            fees,
            donations,
            governance_activity_reset,
            withdrawals: withdrawals.into_iter(),
            add: store::Columns {
                utxo: utxo.produced.into_iter().map(|(input, output)| (input, Arc::unwrap_or_clone(output))),
                pools: add_pools(pools.registered.into_iter()),
                accounts: add_accounts(accounts.registered.into_iter()),
                dreps: add_dreps(dreps.registered.into_iter()),
                cc_members: add_committee(committee.registered.into_iter()),
                proposals: add_proposals(proposals.into_iter()),
                votes: votes.produced.into_iter(),
            },
            remove: store::Columns {
                utxo: utxo.consumed.into_iter(),
                pools: pools.unregistered.into_iter(),
                accounts: accounts.unregistered.into_iter(),
                dreps: remove_dreps(dreps.unregistered.into_iter(), dreps_deregistrations),
                cc_members: {
                    debug_assert!(
                        committee.unregistered.is_empty(),
                        "committee can only ever produce bind left or right"
                    );
                    std::iter::empty()
                },
                proposals: std::iter::empty(),
                votes: {
                    debug_assert!(votes.consumed.is_empty());
                    std::iter::empty()
                },
            },
        }
    }
}

#[cfg(test)]
impl AnchoredVolatileFragment {
    pub fn fixture(slot: u64, pool_id: u8) -> Self {
        use amaru_kernel::{BlockHeight, Hash};

        let tip = Point::Specific(Slot::from(slot), Hash::new([0u8; 32]), BlockHeight::from(slot));
        let pool = PoolId::new([pool_id; 28]);

        Self { anchor: (tip, pool), fragment: VolatileFragment::default() }
    }
}

// ------------------------------------------------------------------------------------------- StoreUpdate

pub struct StoreUpdate<W, A, R> {
    pub point: Point,
    pub issuer: PoolId,
    pub fees: Lovelace,
    pub donations: Lovelace,
    // Optional expiry epochs to credit existing DReps after the end of a dormant period.
    pub governance_activity_reset: Option<GovernanceActivityReset>,
    pub withdrawals: W,
    pub add: A,
    pub remove: R,
}

// ------------------------------------------------------------------------------------------- Pools

pub(crate) fn add_pools(
    iterator: impl Iterator<Item = (PoolId, Registrations<Arc<(PoolParams, CertificatePointer, Lovelace)>>)>,
) -> impl Iterator<Item = pools::Value> {
    iterator.flat_map(move |(_, registrations)| {
        registrations
            .into_iter()
            .map(|registration| {
                let (params, pointer, deposit) = Arc::unwrap_or_clone(registration);
                (params, pointer, deposit)
            })
            .collect::<Vec<_>>()
    })
}

// ---------------------------------------------------------------------------------------- Accounts

pub(crate) fn add_accounts(
    iterator: impl Iterator<Item = (Credential, Bind<(PoolId, CertificatePointer), (DRep, CertificatePointer), Lovelace>)>,
) -> impl Iterator<Item = (accounts::Key, accounts::Value)> {
    iterator.map(|(credential, Bind { left: pool, right: drep, value: deposit })| {
        // A bound deposit denotes a (re-)registration within the window (see DiffBind::register);
        // without one, only delegations changed and the account is known to exist already.
        let value = match deposit {
            Some(deposit) => accounts::Value::Create { pool, drep, deposit, rewards: 0 },
            None => accounts::Value::Update { pool, drep },
        };
        (credential, value)
    })
}

// ------------------------------------------------------------------------------------------- DReps

pub(crate) fn add_dreps(
    iterator: impl Iterator<Item = (Credential, Bind<Box<Anchor>, Empty, DRepRegistration>)>,
) -> impl Iterator<Item = (dreps::Key, dreps::Value)> {
    iterator.map(move |(credential, Bind { left: anchor, right: _, value: registration }): (_, Bind<_, Empty, _>)| {
        (
            credential,
            match registration {
                None => dreps::Value::Update { anchor },
                Some(registration) => dreps::Value::Create { registration, anchor },
            },
        )
    })
}

pub(crate) fn remove_dreps(
    iterator: impl Iterator<Item = Credential>,
    mut deregistrations: DRepDeregistrations,
) -> impl Iterator<Item = (dreps::Key, CertificatePointer)> {
    iterator.filter_map(move |credential| {
        #[expect(clippy::expect_used)]
        let pointer =
            deregistrations.remove(&credential).expect("every 'unregistered' drep must have a matching deregistration");

        pointer.map(|pointer| (credential, pointer))
    })
}

// ------------------------------------------------------------------------ Constitutional Committee

pub(crate) fn add_committee(
    iterator: impl Iterator<Item = (Credential, Bind<ConstitutionalCommitteeMemberStatus, Epoch, Empty>)>,
) -> impl Iterator<Item = (cc_members::Key, cc_members::Value)> {
    iterator.map(|(credential, bind)| (credential, (bind.left, bind.right)))
}

// --------------------------------------------------------------------------------------- Proposals

pub(crate) fn add_proposals(
    iterator: impl Iterator<Item = (ProposalId, Arc<ProposalState>)>,
) -> impl Iterator<Item = (proposals::Key, proposals::Value)> {
    iterator.map(|(proposal_id, value)| {
        let ProposalState { proposed_in, valid_until, proposal } = Arc::unwrap_or_clone(value);
        (proposal_id, proposals::Value { proposed_in, valid_until, proposal })
    })
}
