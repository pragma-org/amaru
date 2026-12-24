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

//! Storage round trips and fixed CBOR fixtures for Cardano types.

use proptest::prelude::{Just, Strategy, any, prop_oneof};

use crate::{
    Anchor, ExUnits, InlineData, MemoizedPlutusData, NonEmptyVecSet, PoolMetadata, RatificationStatus, Redeemer,
    RedeemerTag, VecSet,
    cardano::native_script::{NativeScriptTree, any_native_script_tree},
    storage_roundtrip,
};

storage_roundtrip!(anchor, Anchor);
storage_roundtrip!(ballot, Ballot);
storage_roundtrip!(ballot_id, BallotId);
storage_roundtrip!(certificate_pointer, CertificatePointer);
storage_roundtrip!(constitution, Constitution);
storage_roundtrip!(constitutional_committee_member_status, ConstitutionalCommitteeMemberStatus);
storage_roundtrip!(constitutional_committee_status, ConstitutionalCommitteeStatus);
storage_roundtrip!(cost_models, CostModels);
storage_roundtrip!(credential, Credential);
storage_roundtrip!(drep, DRep);
storage_roundtrip!(drep_voting_thresholds, DRepVotingThresholds);
storage_roundtrip!(ex_units, ExUnits);
storage_roundtrip!(ex_units_prices, ExUnitPrices);
storage_roundtrip!(governance_action, GovernanceAction);
storage_roundtrip!(inline_data, InlineData, any::<MemoizedPlutusData>().prop_map(InlineData));
storage_roundtrip!(native_script_tree, NativeScriptTree, any_native_script_tree(3));
storage_roundtrip!(non_empty_vec_set, NonEmptyVecSet<u8>, any::<NonEmptyVecSet<u8>>());
storage_roundtrip!(pool_params, PoolParams);
storage_roundtrip!(pool_voting_thresholds, PoolVotingThresholds);
storage_roundtrip!(pots, Pots);
storage_roundtrip!(proposal, Proposal);
storage_roundtrip!(proposal_id, ProposalId);
storage_roundtrip!(proposal_pointer, ProposalPointer);
storage_roundtrip!(proposals_roots, ProposalsRoots);
storage_roundtrip!(protocol_parameters, ProtocolParameters);
storage_roundtrip!(protocol_parameters_update, ProtocolParamUpdate);
storage_roundtrip!(
    ratification_status,
    RatificationStatus,
    prop_oneof![Just(RatificationStatus::Ratified), Just(RatificationStatus::NotRatified)]
);
storage_roundtrip!(
    redeemer,
    Redeemer,
    (
        prop_oneof![
            Just(RedeemerTag::Spend),
            Just(RedeemerTag::Mint),
            Just(RedeemerTag::Cert),
            Just(RedeemerTag::Reward),
            Just(RedeemerTag::Vote),
            Just(RedeemerTag::Propose),
        ],
        any::<u32>(),
        any::<MemoizedPlutusData>(),
        any::<ExUnits>(),
    )
        .prop_map(|(tag, index, data, ex_units)| Redeemer { tag, index, data, ex_units })
);
storage_roundtrip!(relay, Relay);
storage_roundtrip!(transaction_input, TransactionInput);
storage_roundtrip!(transaction_pointer, TransactionPointer);
storage_roundtrip!(vec_set, VecSet<u8>, proptest::collection::btree_set(any::<u8>(), 0..50).prop_map(VecSet::from));
storage_roundtrip!(vote, Vote);
storage_roundtrip!(voter, Voter);

storage_roundtrip!(
    pool_metadata,
    PoolMetadata,
    any::<Anchor>().prop_map(|anchor| PoolMetadata {
        url: anchor.url,
        content_hash: anchor.content_hash.as_ref().to_vec().into(),
    })
);

// Keep the fixture bytes independent of the encoder so matching changes to both codecs cannot hide a format change.
mod non_regression {
    use crate::{
        Anchor, Ballot, BallotId, BytesExt, CertificatePointer, Constitution, ConstitutionalCommitteeMemberStatus,
        ConstitutionalCommitteeStatus, CostModels, Credential, DRep, DRepVotingThresholds, ExUnitPrices, ExUnits,
        GovernanceAction, Hash, InlineData, MemoizedPlutusData, MonetaryExpansionRate, Network, NonEmptyVecSet,
        PROTOCOL_VERSION_11, PlutusData, PoolId, PoolMetadata, PoolParams, PoolVotingThresholds, Pots, Proposal,
        ProposalId, ProposalPointer, ProposalsRoots, ProtocolParamUpdate, ProtocolParameters, RatificationStatus,
        RationalNumber, Redeemer, RedeemerTag, Relay, RewardAccount, Slot, ToStoredCbor, TransactionInput,
        TransactionPointer, TreasuryExpansionRate, UnitRationalNumber, VecSet, Vote, Voter,
        cardano::native_script::NativeScriptTree,
        cbor::{self, Storage},
        protocol_version::PROTOCOL_VERSION_12,
    };

    #[test]
    fn reads_pots() {
        assert_fixture("8401020304", Pots { treasury: 1, reserves: 2, fees: 3, donations: 4 });
    }

    #[test]
    fn reads_ratification_status() {
        assert_fixture("f4", RatificationStatus::NotRatified);
        assert_fixture("f5", RatificationStatus::Ratified);
    }

    #[test]
    fn reads_transaction_pointer() {
        assert_fixture("82182a01", TransactionPointer { slot: Slot::new(42), transaction_index: 1 });
    }

    #[test]
    fn reads_certificate_pointer() {
        let transaction = TransactionPointer { slot: Slot::new(42), transaction_index: 1 };
        assert_fixture("8282182a0102", CertificatePointer { transaction, certificate_index: 2 });
    }

    #[test]
    fn reads_proposal_pointer() {
        let transaction = TransactionPointer { slot: Slot::new(42), transaction_index: 1 };
        assert_fixture("8282182a0103", ProposalPointer { transaction, proposal_index: 3 });
    }

    #[test]
    fn reads_transaction_input() {
        let transaction_id = Hash::new([0xab; 32]);
        assert_fixture(
            "825820abababababababababababababababababababababababababababababababab182a",
            TransactionInput { transaction_id, index: 42 },
        );
    }

    #[test]
    fn reads_credential() {
        let hash = Hash::new([0x11; 28]);
        assert_fixture("8200581c11111111111111111111111111111111111111111111111111111111", Credential::KeyHash(hash));
        assert_fixture(
            "8201581c11111111111111111111111111111111111111111111111111111111",
            Credential::ScriptHash(hash),
        );
    }

    #[test]
    fn reads_pool_id() {
        assert_fixture(
            "581c22222222222222222222222222222222222222222222222222222222",
            PoolId::from(Hash::new([0x22; 28])),
        );
    }

    #[test]
    fn reads_proposal_id() {
        let transaction_id = Hash::new([0xab; 32]);
        assert_fixture(
            "825820abababababababababababababababababababababababababababababababab03",
            ProposalId { transaction_id, proposal_index: 3 },
        );
    }

    #[test]
    fn reads_slot() {
        assert_fixture("193039", Slot::from(12_345u64));
    }

    #[test]
    fn reads_ballot_id() {
        let proposal = ProposalId { transaction_id: Hash::new([0xab; 32]), proposal_index: 3 };
        let hash = Hash::new([0x11; 28]);
        for (voter, fixture) in [
            (
                Voter::ConstitutionalCommitteeKey(hash),
                concat!(
                    "82825820abababababababababababababababababababababababababababababababab03820058",
                    "1c11111111111111111111111111111111111111111111111111111111",
                ),
            ),
            (
                Voter::ConstitutionalCommitteeScript(hash),
                concat!(
                    "82825820abababababababababababababababababababababababababababababababab03820158",
                    "1c11111111111111111111111111111111111111111111111111111111",
                ),
            ),
            (
                Voter::DRepKey(hash),
                concat!(
                    "82825820abababababababababababababababababababababababababababababababab03820258",
                    "1c11111111111111111111111111111111111111111111111111111111",
                ),
            ),
            (
                Voter::DRepScript(hash),
                concat!(
                    "82825820abababababababababababababababababababababababababababababababab03820358",
                    "1c11111111111111111111111111111111111111111111111111111111",
                ),
            ),
            (
                Voter::StakePoolKey(PoolId::from(Hash::new([0x22; 28]))),
                concat!(
                    "82825820abababababababababababababababababababababababababababababababab03820458",
                    "1c22222222222222222222222222222222222222222222222222222222",
                ),
            ),
        ] {
            assert_fixture(fixture, BallotId { proposal, voter });
        }
    }

    #[test]
    fn reads_ballot() {
        assert_fixture(
            "8201826e68747470733a2f2f612e7465737458203333333333333333333333333333333333333333333333333333333333333333",
            Ballot::new(Vote::Yes, Some(anchor())),
        );
    }

    #[test]
    fn reads_anchor() {
        assert_fixture(
            "826e68747470733a2f2f612e7465737458203333333333333333333333333333333333333333333333333333333333333333",
            anchor(),
        );
    }

    #[test]
    fn reads_constitution() {
        assert_fixture(
            concat!(
                "82826e68747470733a2f2f612e74657374",
                "58203333333333333333333333333333333333333333333333333333333333333333",
                "581c11111111111111111111111111111111111111111111111111111111",
            ),
            Constitution { anchor: anchor(), guardrail_script: Some(Hash::new([0x11; 28])) },
        );
    }

    #[test]
    fn reads_constitutional_committee_member_status() {
        assert_fixture(
            "82008200581c11111111111111111111111111111111111111111111111111111111",
            ConstitutionalCommitteeMemberStatus::DelegatedToHotCredential(Credential::KeyHash(Hash::new([0x11; 28]))),
        );
    }

    #[test]
    fn reads_constitutional_committee_status() {
        assert_fixture(
            "8201d81e820203",
            ConstitutionalCommitteeStatus::Trusted { threshold: RationalNumber::new(2, 3).unwrap() },
        );
    }

    #[test]
    fn reads_cost_models() {
        assert_fixture("a2028201200481182a", cost_models());
    }

    #[test]
    fn reads_drep() {
        assert_fixture(
            "8201581c11111111111111111111111111111111111111111111111111111111",
            DRep::Script(Hash::new([0x11; 28])),
        );
    }

    #[test]
    fn reads_drep_voting_thresholds() {
        assert_fixture(
            concat!(
                "8ad81e82010bd81e82020bd81e82030bd81e82040bd81e82050b",
                "d81e82060bd81e82070bd81e82080bd81e82090bd81e820a0b"
            ),
            drep_thresholds(),
        );
    }

    #[test]
    fn reads_ex_units() {
        assert_fixture("82182a1903e8", ExUnits { mem: 42, steps: 1000 });
    }

    #[test]
    fn reads_ex_units_prices() {
        assert_fixture("82d81e820102d81e820103", prices());
    }

    #[test]
    fn reads_governance_action() {
        assert_fixture("8301f6820c00", GovernanceAction::HardForkInitiation(None, PROTOCOL_VERSION_12));
    }

    #[test]
    fn reads_inline_data() {
        assert_fixture("d8184342abcd", InlineData(MemoizedPlutusData::new(PlutusData::bytes(vec![0xab, 0xcd]))));
    }

    #[test]
    fn reads_native_script_tree() {
        assert_fixture(
            "8201828204182a82051864",
            NativeScriptTree::all(vec![NativeScriptTree::invalid_before(42), NativeScriptTree::invalid_after(100)]),
        );
    }

    #[test]
    fn reads_non_empty_vec_set() {
        assert_fixture("830103182a", NonEmptyVecSet::try_from(vec![1u8, 3, 42]).unwrap());
    }

    #[test]
    fn reads_pool_metadata() {
        assert_fixture(
            "826e68747470733a2f2f612e7465737458203333333333333333333333333333333333333333333333333333333333333333",
            PoolMetadata { url: anchor().url, content_hash: vec![0x33; 32].into() },
        );
    }

    #[test]
    fn reads_pool_params() {
        assert_fixture(
            concat!(
                "89581c22222222222222222222222222222222222222222222222222222222",
                "58204444444444444444444444444444444444444444444444444444444444444444",
                "1901f419012cd81e82010a581de111111111111111111111111111111111111111111111111111111111",
                "81581c1111111111111111111111111111111111111111111111111111111180f6",
            ),
            PoolParams {
                id: PoolId::from(Hash::new([0x22; 28])),
                vrf: Hash::new([0x44; 32]),
                pledge: 500,
                cost: 300,
                margin: UnitRationalNumber::new(1, 10).unwrap(),
                reward_account: reward_account(),
                owners: VecSet::try_from(vec![Hash::new([0x11; 28])]).unwrap(),
                relays: vec![],
                metadata: None,
            },
        );
    }

    #[test]
    fn reads_pool_voting_thresholds() {
        assert_fixture("85d81e82010bd81e82020bd81e82030bd81e82040bd81e82050b", pool_thresholds());
    }

    #[test]
    fn reads_proposal() {
        assert_fixture(
            concat!(
                "841a05f5e100581de1111111111111111111111111111111111111111111111111111111118301f6820c00",
                "826e68747470733a2f2f612e7465737458203333333333333333333333333333333333333333333333333333333333333333",
            ),
            Proposal {
                deposit: 100_000_000,
                reward_account: reward_account(),
                gov_action: GovernanceAction::HardForkInitiation(None, PROTOCOL_VERSION_12),
                anchor: anchor(),
            },
        );
    }

    #[test]
    fn reads_proposals_roots() {
        assert_fixture(
            concat!("bf00f601825820abababababababababababababababababababababababababababababababab03", "02f603f6ff"),
            ProposalsRoots {
                hard_fork: Some(ProposalId { transaction_id: Hash::new([0xab; 32]), proposal_index: 3 }),
                ..Default::default()
            },
        );
    }

    #[test]
    fn reads_protocol_parameters() {
        assert_fixture(
            concat!(
                "981f010203040506070809d81e82010ad81e82010bd81e82010c820b000d0e",
                "a2028201200481182a82d81e820102d81e820103820f10821112131415",
                "85d81e82010bd81e82020bd81e82030bd81e82040bd81e82050b",
                "8ad81e82010bd81e82020bd81e82030bd81e82040bd81e82050b",
                "d81e82060bd81e82070bd81e82080bd81e82090bd81e820a0b",
                "161718181819181a181bd81e82181c01",
            ),
            ProtocolParameters {
                min_fee_a: 1,
                min_fee_b: 2,
                max_block_body_size: 3,
                max_transaction_size: 4,
                max_block_header_size: 5,
                stake_credential_deposit: 6,
                stake_pool_deposit: 7,
                stake_pool_max_retirement_epoch: 8,
                optimal_stake_pools_count: 9,
                pledge_influence: RationalNumber::new(1, 10).unwrap(),
                monetary_expansion_rate: MonetaryExpansionRate::new(1, 11).unwrap(),
                treasury_expansion_rate: TreasuryExpansionRate::new(1, 12).unwrap(),
                protocol_version: PROTOCOL_VERSION_11,
                min_pool_cost: 13,
                lovelace_per_utxo_byte: 14,
                cost_models: cost_models(),
                prices: prices(),
                max_tx_ex_units: ExUnits { mem: 15, steps: 16 },
                max_block_ex_units: ExUnits { mem: 17, steps: 18 },
                max_value_size: 19,
                collateral_percentage: 20,
                max_collateral_inputs: 21,
                pool_voting_thresholds: pool_thresholds(),
                drep_voting_thresholds: drep_thresholds(),
                min_committee_size: 22,
                max_committee_term_length: 23,
                gov_action_lifetime: 24,
                gov_action_deposit: 25,
                drep_deposit: 26,
                drep_expiry: 27,
                min_fee_ref_script_lovelace_per_byte: RationalNumber::new(28, 1).unwrap(),
                max_ref_script_size_per_tx: 200 * 1024,
                max_ref_script_size_per_block: 1024 * 1024,
                ref_script_cost_stride: 25600,
                ref_script_cost_multiplier: RationalNumber::new(12, 10).unwrap(),
            },
        );
    }

    #[test]
    fn reads_protocol_parameters_update() {
        assert_fixture(
            "a200182c03194000",
            ProtocolParamUpdate { minfee_a: Some(44), max_transaction_size: Some(16384), ..Default::default() },
        );
    }

    #[test]
    fn reads_redeemer() {
        assert_fixture(
            "84010342abcd82182a1903e8",
            Redeemer {
                tag: RedeemerTag::Mint,
                index: 3,
                data: MemoizedPlutusData::new(PlutusData::bytes(vec![0xab, 0xcd])),
                ex_units: ExUnits { mem: 42, steps: 1000 },
            },
        );
    }

    #[test]
    fn reads_relay() {
        assert_fixture("820266612e74657374", Relay::MultiHostName("a.test".to_owned().try_into().unwrap()));
    }

    #[test]
    fn reads_vec_set() {
        assert_fixture("830103182a", VecSet::try_from(vec![1u8, 3, 42]).unwrap());
    }

    #[test]
    fn reads_vote() {
        assert_fixture("02", Vote::Abstain);
    }

    #[test]
    fn reads_voter() {
        assert_fixture(
            "8203581c11111111111111111111111111111111111111111111111111111111",
            Voter::DRepScript(Hash::new([0x11; 28])),
        );
    }

    fn anchor() -> Anchor {
        Anchor { url: "https://a.test".to_owned().try_into().unwrap(), content_hash: Hash::new([0x33; 32]) }
    }

    fn reward_account() -> RewardAccount {
        RewardAccount::new(Network::Mainnet, Credential::KeyHash(Hash::new([0x11; 28])))
    }

    fn cost_models() -> CostModels {
        CostModels { plutus_v3: Some(vec![1, -1]), unknown: [(4, vec![42])].into(), ..Default::default() }
    }

    fn prices() -> ExUnitPrices {
        ExUnitPrices { mem_price: RationalNumber::new(1, 2).unwrap(), step_price: RationalNumber::new(1, 3).unwrap() }
    }

    fn pool_thresholds() -> PoolVotingThresholds {
        PoolVotingThresholds {
            motion_no_confidence: threshold(1),
            committee_normal: threshold(2),
            committee_no_confidence: threshold(3),
            hard_fork_initiation: threshold(4),
            security_voting_threshold: threshold(5),
        }
    }

    fn drep_thresholds() -> DRepVotingThresholds {
        DRepVotingThresholds {
            motion_no_confidence: threshold(1),
            committee_normal: threshold(2),
            committee_no_confidence: threshold(3),
            update_constitution: threshold(4),
            hard_fork_initiation: threshold(5),
            pp_network_group: threshold(6),
            pp_economic_group: threshold(7),
            pp_technical_group: threshold(8),
            pp_governance_group: threshold(9),
            treasury_withdrawal: threshold(10),
        }
    }

    fn threshold(n: u64) -> UnitRationalNumber {
        UnitRationalNumber::new(n, 11).unwrap()
    }

    #[track_caller]
    fn assert_fixture<T: ToStoredCbor + for<'b> cbor::Decode<'b, Storage> + PartialEq + std::fmt::Debug>(
        fixture: &str,
        expected: T,
    ) {
        let bytes = hex::decode(fixture).unwrap();
        assert_eq!(bytes.decode_stored_default_no_leftovers::<T>().unwrap(), expected);
        assert_eq!(expected.encode_stored_default(), bytes);
    }
}
