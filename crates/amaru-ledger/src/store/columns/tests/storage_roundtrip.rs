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

//! Storage round trips and fixed fixtures. The v11 rows come from Amaru 6dd47348fd60.

use amaru_kernel::storage_roundtrip;

use crate::store::columns::{accounts, cc_members, dreps, pools, proposals, slots, utxo};

storage_roundtrip!(account, accounts::Row, accounts::tests::any_row(u64::MAX));
storage_roundtrip!(committee_member, cc_members::Row, cc_members::tests::any_row());
storage_roundtrip!(drep, dreps::Row, dreps::tests::any_row(u64::MAX));
storage_roundtrip!(pool, pools::Row, pools::tests::any_row());
storage_roundtrip!(proposal, proposals::Row, proposals::tests::any_row(u64::MAX));
storage_roundtrip!(slot, slots::Row, slots::tests::any_row());
storage_roundtrip!(output, utxo::Value, utxo::tests::any_memoized_transaction_output());

#[cfg(test)]
mod non_regression {
    use amaru_kernel::{
        Address, Anchor, BytesExt, CertificatePointer, ConstitutionalCommitteeMemberStatus, Credential, DRep, Epoch,
        GovernanceAction, Hash, MemoizedDatum, MemoizedTransactionOutput, Network, PoolId, PoolParams, Proposal,
        ProposalPointer, RewardAccount, ShelleyAddress, Slot, ToStoredCbor, TransactionPointer, UnitRationalNumber,
        Value, VecSet, cbor, cbor::Storage, protocol_version::PROTOCOL_VERSION_12,
    };

    use crate::{
        epoch_transition::pools_updates::PoolCertificates,
        store::columns::{accounts, cc_members, dreps, pools, proposals, slots},
    };

    #[test]
    fn reads_v11_account() {
        assert_reads_v11(
            concat!(
                "8482581c22222222222222222222222222222222222222222222222222222222828219303907021a",
                "001e8480828201581c11111111111111111111111111111111111111111111111111111111828219",
                "303907021864",
            ),
            accounts::Row {
                pool: Some((pool_id(), registration())),
                deposit: 2_000_000,
                drep: Some((DRep::Script(Hash::new([0x11; 28])), registration())),
                rewards: 100,
            },
        );
    }

    #[test]
    fn reads_v11_committee_member() {
        let credential = Credential::KeyHash(Hash::new([0x11; 28]));
        assert_reads_v11(
            "8282008200581c111111111111111111111111111111111111111111111111111111111858",
            cc_members::Row {
                status: Some(ConstitutionalCommitteeMemberStatus::DelegatedToHotCredential(credential)),
                valid_until: Some(Epoch::new(88)),
            },
        );
    }

    #[test]
    fn reads_v11_drep() {
        assert_reads_v11(
            concat!(
                "841a1dcd6500826e68747470733a2f2f612e74657374582033333333333333333333333333333333",
                "3333333333333333333333333333333382821930390702185a",
            ),
            dreps::Row {
                deposit: 500_000_000,
                anchor: Some(Box::new(anchor())),
                registered_at: registration(),
                valid_until: Epoch::new(90),
            },
        );
    }

    #[test]
    fn reads_v11_pool() {
        assert_reads_v11(
            concat!(
                "84828219303907021a1dcd650089581c222222222222222222222222222222222222222222222222",
                "22222222582044444444444444444444444444444444444444444444444444444444444444441901",
                "f419012cd81e82010a581de111111111111111111111111111111111111111111111111111111111",
                "81581c1111111111111111111111111111111111111111111111111111111180f69f82f6185bff",
            ),
            pools::Row {
                registered_at: registration(),
                deposit: 500_000_000,
                current_params: PoolParams {
                    id: pool_id(),
                    vrf: Hash::new([0x44; 32]),
                    pledge: 500,
                    cost: 300,
                    margin: UnitRationalNumber::new(1, 10).unwrap(),
                    reward_account: reward_account(),
                    owners: VecSet::try_from(vec![Hash::new([0x11; 28])]).unwrap(),
                    relays: vec![],
                    metadata: None,
                },
                pending_certificates: PoolCertificates::default().with(Epoch::new(91)),
            },
        );
    }

    #[test]
    fn reads_v11_proposal() {
        assert_reads_v11(
            concat!(
                "8382821930390703185c841a05f5e100581de1111111111111111111111111111111111111111111",
                "111111111111118301f6820c00826e68747470733a2f2f612e746573745820333333333333333333",
                "3333333333333333333333333333333333333333333333",
            ),
            proposals::Row {
                proposed_in: ProposalPointer { transaction: transaction(), proposal_index: 3 },
                valid_until: Epoch::new(92),
                proposal: Proposal {
                    deposit: 100_000_000,
                    reward_account: reward_account(),
                    gov_action: GovernanceAction::HardForkInitiation(None, PROTOCOL_VERSION_12),
                    anchor: anchor(),
                },
            },
        );
    }

    #[test]
    fn reads_v11_slot() {
        assert_reads_v11("581c22222222222222222222222222222222222222222222222222222222", slots::Row::new(pool_id()));
    }

    #[test]
    fn reads_v11_output() {
        assert_output(
            "82581d61111111111111111111111111111111111111111111111111111111111a001e8480",
            MemoizedDatum::None,
        );
    }

    #[test]
    fn reads_output_with_datum_hash() {
        assert_output(
            concat!(
                "83581d61111111111111111111111111111111111111111111111111111111111a001e8480",
                "58202222222222222222222222222222222222222222222222222222222222222222",
            ),
            MemoizedDatum::from(Hash::new([0x22; 32])),
        );
    }

    #[track_caller]
    fn assert_output(fixture: &str, datum: MemoizedDatum) {
        let bytes = hex::decode(fixture).unwrap();
        let output: MemoizedTransactionOutput = bytes.decode_stored_default_no_leftovers().unwrap();
        let payment = Credential::KeyHash(Hash::new([0x11; 28]));
        assert_eq!(output.address, Address::Shelley(ShelleyAddress::new(Network::Mainnet, payment, None)));
        assert_eq!(output.value, Value::Coin(2_000_000));
        assert_eq!(output.datum, datum);
        assert_eq!(output.script, None);
        assert_eq!(output.original_size(), bytes.len());
        assert_eq!(output.encode_stored_default(), bytes);
    }

    #[track_caller]
    fn assert_reads_v11<T: for<'b> cbor::Decode<'b, Storage> + PartialEq + std::fmt::Debug>(
        fixture: &str,
        expected: T,
    ) {
        let bytes = hex::decode(fixture).unwrap();
        assert_eq!(bytes.decode_stored_default_no_leftovers::<T>().unwrap(), expected);
    }

    fn transaction() -> TransactionPointer {
        TransactionPointer { slot: Slot::from(12_345u64), transaction_index: 7 }
    }

    fn registration() -> CertificatePointer {
        CertificatePointer { transaction: transaction(), certificate_index: 2 }
    }

    fn pool_id() -> PoolId {
        PoolId::from(Hash::new([0x22; 28]))
    }

    fn reward_account() -> RewardAccount {
        RewardAccount::new(Network::Mainnet, Credential::KeyHash(Hash::new([0x11; 28])))
    }

    fn anchor() -> Anchor {
        Anchor { url: "https://a.test".to_owned().try_into().unwrap(), content_hash: Hash::new([0x33; 32]) }
    }
}
