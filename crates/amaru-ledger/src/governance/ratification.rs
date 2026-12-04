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

use std::{collections::BTreeMap, rc::Rc};

use amaru_kernel::{
    Ballot, Constitution, ConstitutionalCommitteeUpdate, Credential, DRep, Epoch, EraHistory, Lovelace, OrphanProposal,
    PoolId, ProposalEnum, ProposalId, ProposalsRootsRc, ProtocolParameters, RatificationStatus, Vote, Voter,
    rational_number::SafeRatio,
};
use amaru_observability::{debug_span, info_span};
use num::Zero;
use tracing::{Span, field};

use crate::{
    store::{Snapshot, StoreError},
    summary::stake_distribution::StakeDistribution,
};

mod constitutional_committee;
pub use constitutional_committee::ConstitutionalCommittee;

mod dreps;

mod stake_pools;

mod proposals_forest;
pub use proposals_forest::*;

mod proposals_tree;

/// All informations needed to ratify votes.
pub struct RatificationContext<'distr> {
    /// The epoch for which this context is for.
    pub epoch: Epoch,

    /// The *current* (live! not from the stake distr snapshot) value of the treasury
    pub treasury: Lovelace,

    /// The computed stake distribution for the epoch
    pub stake_distribution: &'distr StakeDistribution,

    /// Last enacted protocol parameters for this epoch.
    pub protocol_parameters: ProtocolParameters,

    /// Enacted withdrawals during this round of ratification.
    pub withdrawals: BTreeMap<Credential, Lovelace>,

    /// The current constitutional committee, if any. No committee signals a state of
    /// no-confidence.
    pub constitutional_committee: Option<ConstitutionalCommittee>,

    /// An update that occured on the constitutional committee
    pub constitutional_committee_update: Option<ConstitutionalCommitteeUpdate>,

    /// A new constitution that has been voted and approved, if any.
    pub new_constitution: Option<Constitution>,

    /// All latest votes indexed by proposals and voters.
    pub votes: BTreeMap<ProposalId, Vec<(Voter, Ballot)>>,
}

#[derive(Debug, thiserror::Error)]
pub enum RatificationInternalError {
    #[error("invalid operation while creating the proposals forest: {0}")]
    InternalForestCreationError(#[from] ProposalsInsertError<ProposalId>),

    #[error("invalid operation while enacting a proposal: {0}")]
    InternalForestEnactmentError(#[from] ProposalsEnactError<ProposalId>),
}

impl<'distr> RatificationContext<'distr> {
    pub fn new(
        snapshot: impl Snapshot,
        stake_distribution: &'distr StakeDistribution,
        protocol_parameters: ProtocolParameters,
        treasury: Lovelace,
    ) -> Result<Self, StoreError> {
        let epoch = snapshot.epoch();

        info_span!(ledger::governance::NEW_RATIFICATION_CONTEXT, ratifying_epoch = epoch).in_scope(|| {
            let constitutional_committee =
                ConstitutionalCommittee::resolve(&snapshot, stake_distribution.cc_update.clone())?;

            // FIXME: votes entirely stored in-memory
            //
            // This isn't ideal , as we collect all votes in memory here. This is okay-ish on most
            // networks because the number of votes is rather small. Even with 1M+ votes, this shouldn't
            // require much memory; but it becomes a potential attack vector.
            //
            // We must avoid loading ALL votes in memory at once. Especially since we do not prune
            // votes at the moment...
            let mut votes_count: u64 = 0;
            let votes = snapshot.iter_votes()?.fold(BTreeMap::new(), |mut votes, (k, v)| {
                votes_count += 1;
                votes.entry(k.proposal).or_insert_with(Vec::new).push((k.voter, v));
                votes
            });

            let span = Span::current();
            span.record("treasury", treasury);
            span.record("votes", votes_count);

            Ok(RatificationContext {
                epoch,
                treasury,
                stake_distribution,
                protocol_parameters,
                withdrawals: BTreeMap::new(),
                constitutional_committee,
                constitutional_committee_update: None,
                new_constitution: None,
                votes,
            })
        })
    }

    pub fn ratify_proposals(
        &mut self,
        era_history: &EraHistory,
        proposals: Vec<(Rc<ProposalId>, CandidateProposal)>,
        roots: ProposalsRootsRc,
    ) -> Result<(ProposalsRootsRc, BTreeMap<Rc<ProposalId>, RatificationStatus>), RatificationInternalError> {
        info_span!(
            ledger::governance::RATIFY_PROPOSALS,
            epoch = self.epoch,
            roots_protocol_parameters = opt_root(roots.protocol_parameters.as_deref()),
            roots_hard_fork = opt_root(roots.hard_fork.as_deref()),
            roots_constitutional_committee = opt_root(roots.constitutional_committee.as_deref()),
            roots_constitution = opt_root(roots.constitution.as_deref()),
        )
        .in_scope(|| {
            // A forest (i.e. a multitude of trees) that tracks what proposals needs to be ratified,
            // in what order and what are the relationships between proposals; such that, when a
            // proposal is enacted, conflicting proposals (those pointing at the same parent) are
            // pruned.
            let mut forest = ProposalsForest::new(self.epoch, &roots, self.treasury).drain(era_history, proposals)?;

            while let Some((id, (proposal, _))) = forest.next(&self.protocol_parameters) {
                let ratified = Self::new_ratify_span(&id, proposal).in_scope(|| {
                    if self.is_accepted_by_everyone(&id, proposal, self.stake_distribution) {
                        Some((id.clone(), proposal.clone()))
                    } else {
                        None
                    }
                });

                if let Some((id, proposal)) = ratified {
                    Self::new_enact_span(&id, &proposal).in_scope(|| -> Result<(), RatificationInternalError> {
                        forest.enact(id, &proposal)?;
                        self.enact_proposal(proposal);
                        Ok(())
                    })?;
                }
            }

            // Finally, replace the roots in the store. Note that this is pretty much a no-op when no
            // proposals are ratified; but it's just one db key/value update.
            Ok((forest.roots(), forest.end()))
        })
    }

    /// Apply the effect of a (now-approved) proposal to both the current state (i.e. self), and
    /// the persistent store. Note that updates to the store are actually happening *after*, once
    /// the ratification procedure is fully done. So we only stash updates, in order (as some
    /// updates may override some previous update in the same ratification).
    fn enact_proposal(&mut self, proposal: ProposalEnum) {
        match proposal {
            ProposalEnum::ProtocolParameters(params_update, _parent) => {
                self.protocol_parameters.update(*params_update);
            }

            ProposalEnum::HardFork(protocol_version, _parent) => {
                self.protocol_parameters.protocol_version = protocol_version;
            }

            ProposalEnum::ConstitutionalCommittee(update, _parent) => {
                match update.clone() {
                    ConstitutionalCommitteeUpdate::NoConfidence => {
                        self.constitutional_committee = None;
                    }
                    ConstitutionalCommitteeUpdate::ChangeMembers { removed, added, threshold } => {
                        let added_as_inactive =
                            added.iter().map(|(cold_cred, valid_until)| (*cold_cred, (None, *valid_until))).collect();

                        if let Some(committee) = &mut self.constitutional_committee {
                            committee.update(threshold, added_as_inactive, removed.iter().collect());
                        } else {
                            self.constitutional_committee =
                                Some(ConstitutionalCommittee::new(threshold, added_as_inactive));
                        }
                    }
                }

                self.constitutional_committee_update = Some(update);
            }

            ProposalEnum::Constitution(constitution, _parent) => {
                self.new_constitution = Some(constitution);
            }

            ProposalEnum::Orphan(OrphanProposal::TreasuryWithdrawal(withdrawals)) => {
                for (credential, amount) in withdrawals.into_iter() {
                    self.withdrawals.entry(credential).and_modify(|balance| *balance += amount).or_insert(amount);
                }
            }

            ProposalEnum::Orphan(OrphanProposal::NicePoll) => {
                unreachable!("enacted an un-enactable proposal kind ?!")
            }
        }
    }

    fn new_enact_span(id: &ProposalId, proposal: &ProposalEnum) -> Span {
        info_span!(ledger::governance::ENACTING, proposal_id = id.to_string(), proposal_kind = proposal.display_kind())
            .into()
    }

    fn new_ratify_span(id: &ProposalId, proposal: &ProposalEnum) -> Span {
        debug_span!(
            ledger::governance::RATIFYING,
            proposal_id = id.to_string(),
            proposal_kind = proposal.display_kind()
        )
        .into()
    }

    fn is_accepted_by_everyone(
        &self,
        id: &ProposalId,
        proposal: &ProposalEnum,
        stake_distribution: &StakeDistribution,
    ) -> bool {
        let span = Span::current();

        let (dreps_votes, cc_votes, pool_votes) =
            partition_votes(self.votes.get(id).map(|v| v.as_slice()).unwrap_or(&[]));

        // NOTE: because ratification is an expensive operation, and something that we *may* have
        // to replay due to rollbacks, it's important to do the least amount of work possible.
        //
        // If the CC doesn't approve, then the majority of actions can be considered invalid and
        // there's no need to check for DReps nor SPO votes. The following code is thus written in
        // a way that the next governance body is only consulted should the previous one be "no".

        let cc_approved = self.is_accepted_by_constitutional_committee(proposal, cc_votes);

        span.record("approved_by_constitutional_committee", cc_approved);

        if cc_approved {
            let spos_approved = self.is_accepted_by_stake_pool_operators(proposal, pool_votes, stake_distribution);

            span.record("approved_by_pools", spos_approved);

            if spos_approved {
                let dreps_approved =
                    self.is_accepted_by_delegate_representatives(proposal, dreps_votes, stake_distribution);

                span.record("approved_by_dreps", dreps_approved);

                return dreps_approved;
            }
        }

        false
    }

    fn is_accepted_by_constitutional_committee(
        &self,
        proposal: &ProposalEnum,
        votes: BTreeMap<Credential, &Vote>,
    ) -> bool {
        self.constitutional_committee
            .as_ref()
            .and_then(|committee| {
                let threshold =
                    committee.voting_threshold(self.epoch, self.protocol_parameters.min_committee_size, proposal)?;

                Span::current().record("committee_approval_threshold", field::display(&threshold));

                let tally = || committee.tally(self.epoch, votes);

                Some(threshold == &SafeRatio::zero() || &tally() >= threshold)
            })
            .unwrap_or(matches!(proposal, ProposalEnum::ConstitutionalCommittee(..)))
    }

    fn is_accepted_by_stake_pool_operators(
        &self,
        proposal: &ProposalEnum,
        votes: BTreeMap<&PoolId, &Vote>,
        stake_distribution: &StakeDistribution,
    ) -> bool {
        match stake_pools::voting_threshold(
            self.constitutional_committee.is_none(),
            &self.protocol_parameters.pool_voting_thresholds,
            proposal,
        ) {
            None => false,
            Some(threshold) => {
                Span::current().record("pools_approval_threshold", field::display(&threshold));

                let tally = || stake_pools::tally(proposal, votes, stake_distribution);

                threshold == SafeRatio::zero() || tally() >= threshold
            }
        }
    }

    fn is_accepted_by_delegate_representatives(
        &self,
        proposal: &ProposalEnum,
        votes: BTreeMap<DRep, &Vote>,
        stake_distribution: &StakeDistribution,
    ) -> bool {
        match dreps::voting_threshold(
            self.constitutional_committee.is_none(),
            &self.protocol_parameters.drep_voting_thresholds,
            proposal,
        ) {
            None => false,
            Some(threshold) => {
                Span::current().record("dreps_approval_threshold", field::display(&threshold));

                let tally = || -> SafeRatio { dreps::tally(self.epoch, proposal, votes, stake_distribution) };

                threshold == SafeRatio::zero() || tally() >= threshold
            }
        }
    }
}

// Helpers
// ----------------------------------------------------------------------------

/// Split all the ballots into sub-maps that are specific to each voter types; so that we ease the
/// processing of each category down the line.
fn partition_votes(
    votes: &[(Voter, Ballot)],
) -> (BTreeMap<DRep, &Vote>, BTreeMap<Credential, &Vote>, BTreeMap<&PoolId, &Vote>) {
    votes.iter().fold(
        (BTreeMap::new(), BTreeMap::new(), BTreeMap::new()),
        |(mut dreps, mut committee, mut pools), (voter, ballot)| {
            match voter {
                Voter::ConstitutionalCommitteeKey(hash) => {
                    committee.insert(Credential::KeyHash(*hash), ballot.vote());
                }
                Voter::ConstitutionalCommitteeScript(hash) => {
                    committee.insert(Credential::ScriptHash(*hash), ballot.vote());
                }
                Voter::DRepKey(hash) => {
                    dreps.insert(DRep::Key(*hash), ballot.vote());
                }
                Voter::DRepScript(hash) => {
                    dreps.insert(DRep::Script(*hash), ballot.vote());
                }
                Voter::StakePoolKey(pool_id) => {
                    pools.insert(pool_id, ballot.vote());
                }
            };

            (dreps, committee, pools)
        },
    )
}

fn opt_root(opt: Option<&ProposalId>) -> String {
    opt.map(|r| r.to_compact_string()).unwrap_or_else(|| "none".to_string())
}

// Tests
// ----------------------------------------------------------------------------

#[cfg(any(all(test, not(target_os = "windows")), feature = "test-utils"))]
pub use tests::*;

#[cfg(any(all(test, not(target_os = "windows")), feature = "test-utils"))]
mod tests {
    use std::{sync::LazyLock, time::Duration};

    use amaru_kernel::{Epoch, EraBound, EraHistory, EraName, EraParams, EraSummary, Slot};

    // Technically higher than the actual gap we may see in 'real life', but, why not.
    pub const MAX_ARBITRARY_EPOCH: u64 = 10;
    pub const MIN_ARBITRARY_EPOCH: u64 = 0;

    pub static ERA_HISTORY: LazyLock<EraHistory> = LazyLock::new(|| {
        EraHistory::new(
            &[EraSummary {
                start: EraBound { time: Duration::from_secs(0), slot: Slot::from(0), epoch: Epoch::from(0) },
                end: None,
                params: EraParams {
                    // Pick an epoch length such that epochs falls within the min and max bounds;
                    // knowing that slots ranges across all u64.
                    epoch_size_slots: u64::MAX / (MAX_ARBITRARY_EPOCH - MIN_ARBITRARY_EPOCH + 1),
                    slot_length: Duration::from_secs(1),
                    era_name: EraName::Conway,
                },
            }],
            Slot::from(0),
        )
    });

    #[cfg(all(test, not(target_os = "windows")))]
    mod internal {
        use std::{collections::BTreeMap, rc::Rc};

        use amaru_kernel::{
            Ballot, DRep, Epoch, GovernanceAction, Hash, PREPROD_DEFAULT_PROTOCOL_PARAMETERS, ProposalId,
            ProposalPointer, ProposalsRootsRc, ProtocolParamUpdate, ProtocolVersion, RatificationStatus,
            TransactionPointer, UnitRationalNumber, Vote, Voter, safe_ratio,
            utils::tests::{assert_strategy_sometimes_fails, run_strategy},
        };
        use proptest::{prelude::*, test_runner::RngSeed};

        use super::*;
        use crate::{
            DRepState, PoolState,
            governance::ratification::{CandidateProposal, ConstitutionalCommittee, RatificationContext},
            summary::stake_distribution::{
                StakeDistribution,
                tests::{any_drep_state, any_pool_state},
            },
        };

        fn proposal_id(id: u8) -> Rc<ProposalId> {
            Rc::new(ProposalId { transaction_id: Hash::new([id; 32]), proposal_index: 0 })
        }

        fn hard_fork(parent: Option<u8>, major_version: u32) -> GovernanceAction {
            GovernanceAction::HardForkInitiation(
                parent.map(|id| *proposal_id(id)),
                ProtocolVersion::new(major_version, 0),
            )
        }

        fn candidate(
            id: u8,
            valid_until: u64,
            governance_action: GovernanceAction,
        ) -> (Rc<ProposalId>, CandidateProposal) {
            (
                proposal_id(id),
                CandidateProposal {
                    valid_until: Epoch::from(valid_until),
                    proposed_in: ProposalPointer {
                        transaction: TransactionPointer { slot: Slot::from(u64::from(id)), transaction_index: 0 },
                        proposal_index: 0,
                    },
                    governance_action,
                },
            )
        }

        fn ratification_context(distribution: &StakeDistribution) -> RatificationContext<'_> {
            let zero = UnitRationalNumber::zero();
            let mut protocol_parameters = PREPROD_DEFAULT_PROTOCOL_PARAMETERS.clone();
            protocol_parameters.min_committee_size = 0;
            protocol_parameters.pool_voting_thresholds.hard_fork_initiation = zero;
            protocol_parameters.drep_voting_thresholds.hard_fork_initiation = zero;
            protocol_parameters.drep_voting_thresholds.pp_governance_group = zero;

            RatificationContext {
                epoch: Epoch::from(1),
                treasury: 0,
                stake_distribution: distribution,
                protocol_parameters,
                withdrawals: BTreeMap::new(),
                constitutional_committee: Some(ConstitutionalCommittee::new(safe_ratio(0, 1), BTreeMap::new())),
                constitutional_committee_update: None,
                new_constitution: None,
                votes: BTreeMap::new(),
            }
        }

        #[test]
        fn earlier_proposal_cannot_be_revived_by_a_later_enactment() {
            let distribution = StakeDistribution::default();
            let mut ctx = ratification_context(&distribution);
            let lowered_thresholds = ctx.protocol_parameters.drep_voting_thresholds.clone();
            ctx.protocol_parameters.drep_voting_thresholds.hard_fork_initiation =
                UnitRationalNumber::new(1, 1).unwrap();

            let (roots, pruned_proposals) = ctx
                .ratify_proposals(
                    &ERA_HISTORY,
                    vec![
                        // Not enacted initially due to a too high drep_voting_thresholds.
                        // Eventually dropped due to expiry.
                        candidate(1, 1, hard_fork(None, 12)),
                        // Not enacted initially due to a too high drep_voting_thresholds.
                        candidate(2, 5, hard_fork(None, 12)),
                        // Enacted, lowering the threshold;
                        candidate(
                            3,
                            5,
                            GovernanceAction::ParameterChange(
                                None,
                                Box::new(ProtocolParamUpdate {
                                    drep_voting_thresholds: Some(lowered_thresholds),
                                    ..Default::default()
                                }),
                                None,
                            ),
                        ),
                    ],
                    ProposalsRootsRc::default(),
                )
                .unwrap();

            assert_eq!(
                roots.hard_fork, None,
                "hard fork proposal should not be re-evaluated and should remain non-enacted"
            );
            assert_eq!(
                pruned_proposals,
                BTreeMap::from([
                    (proposal_id(1), RatificationStatus::NotRatified),
                    (proposal_id(3), RatificationStatus::Ratified),
                ])
            );
        }

        #[test]
        fn final_epoch_enactment_still_expires_delayed_proposals_and_their_descendants() {
            let distribution = StakeDistribution::default();
            let mut ctx = ratification_context(&distribution);
            let (roots, pruned_proposals) = ctx
                .ratify_proposals(
                    &ERA_HISTORY,
                    vec![
                        candidate(1, 1, hard_fork(None, 12)),
                        candidate(2, 1, hard_fork(Some(1), 13)),
                        candidate(3, 5, hard_fork(Some(2), 14)),
                        candidate(4, 5, hard_fork(Some(1), 13)),
                    ],
                    ProposalsRootsRc::default(),
                )
                .unwrap();

            assert_eq!(roots.hard_fork, Some(proposal_id(1)));
            assert_eq!(
                pruned_proposals,
                BTreeMap::from([
                    (proposal_id(1), RatificationStatus::Ratified),
                    (proposal_id(2), RatificationStatus::NotRatified),
                    (proposal_id(3), RatificationStatus::NotRatified),
                ])
            );
        }

        prop_compose! {
            fn any_simple_governance_action()(governance_action in any::<GovernanceAction>()) -> GovernanceAction {
                use GovernanceAction::*;

                match governance_action {
                    ParameterChange(_, update, guardrails) => ParameterChange(None, update, guardrails),
                    HardForkInitiation(_, version) => HardForkInitiation(None, version),
                    TreasuryWithdrawals(withdrawals, guardrails) => TreasuryWithdrawals(withdrawals, guardrails),
                    NoConfidence(_) => NoConfidence(None),
                    UpdateCommittee(_, removed, _added, quorum) => UpdateCommittee(None, removed, Default::default(), quorum),
                    NewConstitution(_, constitution) => NewConstitution(None, constitution),
                    Information => Information,
                }
            }
        }

        proptest! {
            #[test]
            fn can_ratify_committee_update_in_no_confidence(governance_action in any_simple_governance_action()) {
                let pool = PoolState { stake: 100, voting_stake: 100, ..run_strategy(any_pool_state()) };
                let pool_id = pool.parameters.id;
                let drep = Hash::new([2; 28]);
                let drep_state = DRepState { voting_stake: pool.voting_stake, ..run_strategy(any_drep_state(2, 2)) };

                let distribution = StakeDistribution {
                    active_stake: pool.stake,
                    pools_voting_stake: pool.voting_stake,
                    dreps_voting_stake: drep_state.voting_stake,
                    pools: [(pool_id, pool)].into(),
                    dreps: [(DRep::Key(drep), drep_state)].into(),
                    ..Default::default()
                };

                let (proposal_id_ref, proposal) = candidate(1, 1, governance_action.clone());

                let yes = || Ballot::new(Vote::Yes, None);

                let mut ctx =
                    RatificationContext {
                        constitutional_committee: None,
                        votes: [(
                            *proposal_id_ref,
                            vec![
                                (Voter::StakePoolKey(pool_id), yes()),
                                (Voter::DRepKey(drep), yes()),
                            ],
                        )].into(),
                        ..ratification_context(&distribution)
                    };

                let (roots, _pruned_proposals) = ctx
                    .ratify_proposals(&ERA_HISTORY, vec![(proposal_id_ref, proposal)], ProposalsRootsRc::default())
                    .unwrap();

                prop_assert_eq!(
                    roots.constitutional_committee.is_some(),
                    matches!(
                        &governance_action,
                        GovernanceAction::NoConfidence(..) | GovernanceAction::UpdateCommittee(..)
                    ),
                );

                prop_assert_eq!(
                    ctx.constitutional_committee.is_some(),
                    matches!(&governance_action, GovernanceAction::UpdateCommittee(..)),
                );
            }
        }

        proptest! {
            #[test]
            fn prop_era_history_yields_within_epoch_bounds(pointer in any::<ProposalPointer>()) {
                let epoch = ERA_HISTORY.slot_to_epoch(pointer.slot(), pointer.slot()).unwrap();
                prop_assert!(
                    epoch >= Epoch::from(MIN_ARBITRARY_EPOCH) && epoch <= Epoch::from(MAX_ARBITRARY_EPOCH),
                    "generated a pointer outside of the configured epoch range; epoch = {epoch}"
                );
            }
        }

        #[test]
        fn prop_proposal_pointer_sometimes_min_epoch() {
            assert_strategy_sometimes_fails(
                any::<ProposalPointer>(),
                ProptestConfig { rng_seed: RngSeed::Fixed(42), ..ProptestConfig::default() },
                |pointer| {
                    let epoch = ERA_HISTORY.slot_to_epoch(pointer.slot(), pointer.slot()).unwrap();
                    prop_assert!(epoch != Epoch::from(MIN_ARBITRARY_EPOCH));
                    Ok(())
                },
            );
        }

        #[test]
        fn prop_proposal_pointer_sometimes_max_epoch() {
            assert_strategy_sometimes_fails(
                any::<ProposalPointer>(),
                ProptestConfig { rng_seed: RngSeed::Fixed(42), ..ProptestConfig::default() },
                |pointer| {
                    let epoch = ERA_HISTORY.slot_to_epoch(pointer.slot(), pointer.slot()).unwrap();
                    prop_assert!(epoch != Epoch::from(MAX_ARBITRARY_EPOCH));
                    Ok(())
                },
            );
        }
    }
}
