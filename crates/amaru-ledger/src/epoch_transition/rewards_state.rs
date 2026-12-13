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

use std::{collections::BTreeSet, marker::PhantomData, sync::Arc};

use amaru_kernel::{Credential, Lovelace, SortedPairs};

use crate::AccountState;

/// A type-level marker to carry certain state information alongside the 'Rewards' type.
pub trait KnownRewardState {
    type UnclaimedRewards;
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Computed;
impl KnownRewardState for Computed {
    type UnclaimedRewards = ();
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Effective;
impl KnownRewardState for Effective {
    /// The accounts whose rewards are unclaimed (they unregistered during the epoch). Only the keys
    /// are kept: the amounts live in the shared `accounts` map, so an `Effective` differs from a
    /// `Computed` by nothing more than this small set of markers.
    type UnclaimedRewards = Arc<BTreeSet<Credential>>;
}

/// A slim version of the rewards summary trimmed from other fields which are no longer necessary
/// to remember at this point.
///
/// It comes with a 'STEP' type parameter which we used to make apparent the transition between
/// computed and effective rewards that occur at the epoch boundary. It ensures that we don't
/// misuse computed rewards too early, and it reduces the amount of boilerplate in having to create
/// multiple types.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Rewards<STEP: KnownRewardState + Clone> {
    /// A type-level marker for 'STEP'
    step: PhantomData<STEP>,

    /// Amount to be subtracted from the reserves
    delta_reserves: Lovelace,

    /// Amount to be paid to the treasury
    delta_treasury: Lovelace,

    /// Total rewards across all accounts, including potentially unclaimed ones.
    total_rewards: Lovelace,

    /// Per-account rewards, determined from their relative stake and their delegatee. This holds
    /// *every* account with a reward, whether or not it is still registered; the `Effective` step
    /// carves out the unclaimed ones through `unclaimed`. It is behind an `Arc` so that converting
    /// between `Effective` and `Computed` (and snapshotting the overlay for rollback recovery)
    /// shares this map rather than copying it.
    accounts: Arc<SortedPairs<Credential, AccountState>>,

    /// Known (paid) pools owners at the time the rewards were calculated that received non-zero
    /// rewards.
    ///
    /// A pool's reward account is an arbitrary stake credential the protocol never requires to be
    /// registered, and the pool may have changed or dropped it between the moment the rewards were
    /// computed and the moment they need to be paid;
    pools_owners: Arc<BTreeSet<Credential>>,

    /// The accounts whose rewards are unclaimed because they were no longer registered at the epoch
    /// boundary. For `Effective` this is the set of such account keys (their amounts stay in
    /// `accounts` and are summed back into the treasury); for `Computed` it is `()`. Rolling an
    /// `Effective` back to a `Computed` is therefore just dropping this set, and the reverse is
    /// re-attaching it. Neither touches `accounts`.
    unclaimed: STEP::UnclaimedRewards,
}

impl<STEP: KnownRewardState + Clone> Rewards<STEP> {
    /// The credentials credited a pool owner, against which payability must be resolved. See
    /// the note on the field itself.
    pub fn pools_owners(&self) -> BTreeSet<&Credential> {
        self.pools_owners.iter().collect()
    }
}

impl Rewards<Computed> {
    pub fn new(
        delta_reserves: Lovelace,
        delta_treasury: Lovelace,
        total_rewards: Lovelace,
        accounts: SortedPairs<Credential, AccountState>,
        pools_owners: BTreeSet<Credential>,
    ) -> Self {
        Self {
            delta_reserves,
            delta_treasury,
            total_rewards,
            accounts: Arc::new(accounts),
            pools_owners: Arc::new(pools_owners),
            unclaimed: (),
            step: PhantomData,
        }
    }

    // Resolve all accounts that have received rewards but aren't payable because they no longer
    // exist or have never existed. This can happen because of two reasons:
    //
    // - The account was simply unregistered.
    // - The account was configured as pool owner but was never registered.
    pub fn unclaimed_rewards(
        &self,
        unreachable_accounts: impl IntoIterator<Item = Credential>,
    ) -> BTreeSet<Credential> {
        unreachable_accounts
            .into_iter()
            .filter(|credential| self.accounts.get(credential).is_some_and(|st| st.rewards > 0))
            .collect()
    }
}

impl Rewards<Effective> {
    /// Compute the effective rewards from the accounts that are no longer registered at the epoch
    /// boundary.
    ///
    /// The full per-account map is shared as-is; we only flag which accounts are *unclaimed*, i.e.
    /// have a reward but were no longer registered at the epoch boundary. Their amounts stay in the
    /// shared map (they are folded back into the treasury via [`Self::delta_treasury`]) but they are
    /// never paid out to the account.
    ///
    /// `unreachable_accounts` may come in any order; only the credentials actually owed a reward
    /// are retained, as the others sway neither [`Self::reward_of`] nor [`Self::unclaimed_rewards`].
    ///
    /// What we hold onto is thus bounded by the rewarded accounts rather than by the number of
    /// accounts that are unreachable at the end of the epoch.
    pub fn new(computed_rewards: Rewards<Computed>, unclaimed: BTreeSet<Credential>) -> Self {
        Self {
            step: PhantomData,
            delta_reserves: computed_rewards.delta_reserves,
            delta_treasury: computed_rewards.delta_treasury,
            total_rewards: computed_rewards.total_rewards,
            accounts: computed_rewards.accounts,
            pools_owners: computed_rewards.pools_owners,
            unclaimed: Arc::new(unclaimed),
        }
    }

    /// The reward payable to a specific account: its computed reward if it is still registered, or
    /// `0` if it is unclaimed (in which case the amount goes to the treasury instead) or has none.
    pub fn reward_of(&self, account: &Credential) -> Lovelace {
        if self.unclaimed.contains(account) { 0 } else { self.accounts.get(account).map(|st| st.rewards).unwrap_or(0) }
    }

    /// Total amount of rewards that couldn't be paid to accounts because they unregistered between
    /// the moment the rewards were calculated and the moment they needed to be paid out.
    pub fn total_unclaimed_rewards(&self) -> Lovelace {
        self.unclaimed.iter().filter_map(|account| self.accounts.get(account).map(|st| st.rewards)).sum()
    }

    /// Total rewards of ALL accounts, including unclaimed ones.
    pub fn total_rewards(&self) -> Lovelace {
        self.total_rewards
    }

    /// Amount to be paid to the reserves
    pub fn delta_reserves(&self) -> Lovelace {
        self.delta_reserves
    }

    /// Amount to be paid to the treasury, including the rewards left unclaimed by accounts that
    /// unregistered during the epoch.
    pub fn delta_treasury(&self) -> Lovelace {
        self.delta_treasury + self.total_unclaimed_rewards()
    }

    /// Roll an effective rewards summary back to a computed one by dropping the unclaimed markers.
    /// The shared per-account map is handed over untouched (no copy).
    pub fn to_computed(self) -> Rewards<Computed> {
        Rewards {
            step: PhantomData,
            delta_reserves: self.delta_reserves,
            delta_treasury: self.delta_treasury,
            total_rewards: self.total_rewards,
            accounts: self.accounts,
            pools_owners: self.pools_owners,
            unclaimed: (),
        }
    }
}

impl From<Rewards<Effective>> for Rewards<Computed> {
    fn from(rewards: Rewards<Effective>) -> Self {
        rewards.to_computed()
    }
}

#[cfg(test)]
mod test {
    use std::collections::BTreeMap;

    use amaru_kernel::Hash;

    use super::*;

    #[test]
    fn test_recovery() {
        let registered = Credential::ScriptHash(Hash::from([1u8; 28]));
        let unregistered = Credential::ScriptHash(Hash::from([2u8; 28]));

        let mut accounts = BTreeMap::new();
        accounts.insert(registered, AccountState::default().with_rewards(100));
        accounts.insert(unregistered, AccountState::default().with_rewards(42));

        let delta_reserves = 1_000;
        let delta_treasury = 7;
        let pools_owners = BTreeSet::from([registered]);
        let computed_rewards = Rewards::<Computed>::new(
            delta_reserves,
            delta_treasury,
            accounts.values().map(|st| st.rewards).sum(),
            SortedPairs::from(accounts),
            pools_owners.clone(),
        );
        let effective_rewards = Rewards::<Effective>::new(computed_rewards.clone(), BTreeSet::from([unregistered]));

        // The still-registered account is paid its reward; the unregistered one is not (its reward
        // is folded back into the treasury instead).
        assert_eq!(effective_rewards.reward_of(&registered), 100);
        assert_eq!(effective_rewards.reward_of(&unregistered), 0);
        assert_eq!(effective_rewards.delta_reserves(), delta_reserves);
        assert_eq!(effective_rewards.delta_treasury(), delta_treasury + 42);
        assert_eq!(effective_rewards.pools_owners(), pools_owners.iter().collect());

        // Rolling back drops the unclaimed markers, restoring the original computed rewards.
        let rolled_back = effective_rewards.clone().to_computed();
        assert_eq!(rolled_back, computed_rewards, "rollback");
        assert_eq!(rolled_back.pools_owners(), pools_owners.iter().collect());
    }

    /// Unregistered credentials that are owed no reward are dropped: they cannot change what is paid
    /// out nor what goes back to the treasury, and there can be arbitrarily many of them.
    #[test]
    fn unregistered_accounts_without_a_reward_are_not_retained() {
        let rewarded = Credential::ScriptHash(Hash::from([1u8; 28]));
        let rewardless = Credential::ScriptHash(Hash::from([2u8; 28]));

        let accounts = SortedPairs::default().and_push(rewarded, AccountState::default().with_rewards(42));
        let computed_rewards = Rewards::<Computed>::new(1_000, 7, 42, accounts, Default::default());

        // The same credentials repeated, as chaining the unregistration sources may well do.
        let unclaimed = computed_rewards.unclaimed_rewards([rewarded, rewardless, rewarded, rewardless]);
        let effective_rewards = Rewards::<Effective>::new(computed_rewards, unclaimed);

        assert_eq!(effective_rewards.total_unclaimed_rewards(), 42);
        assert_eq!(effective_rewards.reward_of(&rewarded), 0);
        assert_eq!(*effective_rewards.unclaimed, BTreeSet::from([rewarded]));
    }
}
