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

use std::{borrow::Cow, collections::BTreeMap};

use amaru_kernel::{
    Address, Certificate, EMPTY_ASSET_NAME, Hash, MemoizedDatum, MemoizedTransactionOutput, PlutusData, PoolParams,
    TransactionInput, size::DATUM,
};

use crate::{
    IsKnownPlutusVersion, PlutusDataError, PlutusVersion, ToPlutusData, UnsupportedFeature, constr, constr_v1,
    script_context::{
        IsPrePlutusVersion3, OutputReference, PlutusDatums, PlutusMint, PlutusWithdrawals, ScriptContext,
        ScriptPurpose, TxInfo,
    },
};

impl ToPlutusData<1> for OutputReference<'_> {
    fn to_plutus_data(&self) -> Result<PlutusData, PlutusDataError> {
        constr_v1!(0, [self.input, self.output])
    }
}

impl ToPlutusData<1> for ScriptContext<'_> {
    /// Convert a [`ScriptContext`] to the PlutusV1 representation of a `ScriptContext`.
    ///
    /// In PlutusV1 the `ScriptContext` contains:
    ///     - TxInfo
    ///     - ScriptPurpose
    fn to_plutus_data(&self) -> Result<PlutusData, PlutusDataError> {
        constr_v1!(0, [self.tx_info, self.script_purpose])
    }
}

impl ToPlutusData<1> for TxInfo<'_> {
    /// PlutusV1 has no field for reference inputs, so none is serialized. The Haskell ledger still translates each
    /// reference input with the V1 output rules and discards the result (`transTxInInfoV1` in
    /// `Cardano.Ledger.Conway.TxInfo`). An inline datum or a Byron address on a reference input therefore rejects
    /// the transaction.
    fn to_plutus_data(&self) -> Result<PlutusData, PlutusDataError> {
        for reference in &self.reference_inputs {
            if matches!(reference.output.datum, MemoizedDatum::Inline(..)) {
                return Err(PlutusDataError::unsupported_version(UnsupportedFeature::InlineDatums, 1));
            }
            if matches!(reference.output.address, Address::Byron(..)) {
                return Err(PlutusDataError::unsupported_version(UnsupportedFeature::ByronAddressInContext, 1));
            }
        }

        let inputs = &self.inputs;

        let fee = amaru_kernel::Value::Coin(self.fee);

        constr_v1!(
            0,
            [
                inputs,
                self.outputs,
                fee,
                self.mint,
                self.certificates,
                self.withdrawals,
                self.valid_range,
                self.signatories,
                self.data,
                constr_v1!(0, [self.id])?,
            ]
        )
    }
}

impl<const V: u8> ToPlutusData<V> for ScriptPurpose<'_>
where
    PlutusVersion<V>: IsKnownPlutusVersion + IsPrePlutusVersion3,
{
    /// Serialize `ScriptPurpose` as PlutusData for PlutusV1 or PlutusV2.
    ///
    /// # Errors
    /// The following ScriptPurposes cannot be included in PlutusV1 or PlutusV2:
    /// - `ScriptPurpose::Voting`
    /// - `ScriptPurpose::Proposing`
    ///
    /// Serializing any of those will result in a `PlutusDataError`
    fn to_plutus_data(&self) -> Result<PlutusData, PlutusDataError> {
        match self {
            ScriptPurpose::Minting(policy_id) => constr_v1!(0, [policy_id]),
            ScriptPurpose::Spending(input, _) => constr_v1!(1, [input]),
            ScriptPurpose::Rewarding(stake_credential) => {
                constr_v1!(2, [constr_v1!(0, [stake_credential])?])
            }
            ScriptPurpose::Certifying(_ix, certificate) => constr_v1!(3, [certificate]),

            ScriptPurpose::Voting(_) => Err(PlutusDataError::unsupported_version(UnsupportedFeature::VotingPurpose, V)),
            ScriptPurpose::Proposing(_, _) => {
                Err(PlutusDataError::unsupported_version(UnsupportedFeature::ProposingPurpose, V))
            }
        }
    }
}

impl ToPlutusData<1> for amaru_kernel::RewardAccount {
    /// In PlutusV1 and PlutusV2:
    /// Anywhere a `Credential` is used, it is actually an enum with variants `Pointer` and `Credential`
    ///
    /// It is actually not possible (by the ledger serialization) logic to construct a RewardAccount with a `Pointer`, so this can be hardcoded
    fn to_plutus_data(&self) -> Result<PlutusData, PlutusDataError> {
        constr_v1!(0, [self.credential()])
    }
}

impl<const V: u8> ToPlutusData<V> for TransactionInput
where
    PlutusVersion<V>: IsKnownPlutusVersion + IsPrePlutusVersion3,
{
    fn to_plutus_data(&self) -> Result<PlutusData, PlutusDataError> {
        constr!(0, [constr!(0, [self.transaction_id])?, self.index])
    }
}

#[allow(clippy::wildcard_enum_match_arm)]
impl<const V: u8> ToPlutusData<V> for Certificate
where
    PlutusVersion<V>: IsKnownPlutusVersion + IsPrePlutusVersion3,
{
    /// Serialize `Certificate` as PlutusData for PlutusV1 or PlutusV2.
    ///
    /// It's worth noting that the following certificate variants are allowed, but translated to the "old" representation:
    /// - `Certificate::Reg` -> `Certificate::StakeRegistration`
    /// - `Certificate::UnReg` -> `Certificate::StakeDeregistration`
    ///
    /// # Errors
    /// The following Certificates cannot be included in PlutusV1 or PlutusV2:
    /// - `Certificate::VoteDeleg`
    /// - `Certificate::StakeVoteDeleg`
    /// - `Certificate::StakeRegDeleg`
    /// - `Certificate::VoteRegDeleg`
    /// - `Certificate::StakeVoteRegDeleg`
    /// - `Certificate::AuthCommitteeHot`
    /// - `Certificate::ResignCommitteeCold`
    /// - `Certificate::RegDRepCert`
    /// - `Certificate::UnRegDRepCert`
    /// - `Certificate::UpdateDRepCert`
    ///
    /// Serializing any of those will result in a `PlutusDataError`
    ///
    /// In PlutusV1 and PlutusV2:
    /// Anywhere a `Credential` is used, it is actually an enum with variants `Pointer` and `Credential`
    ///
    /// It is actually not possible (by the ledger serialization) logic to construct a Certificate with a `Pointer`, so this can be hardcoded to `Constr(0, [cred])`
    fn to_plutus_data(&self) -> Result<PlutusData, PlutusDataError> {
        match self {
            Certificate::StakeRegistration(stake_credential) => {
                constr!(0, [constr!(0, [stake_credential])?])
            }
            Certificate::Reg(stake_credential, _) => {
                constr!(0, [constr!(0, [stake_credential])?])
            }
            Certificate::StakeDeregistration(stake_credential) => {
                constr!(1, [constr!(0, [stake_credential])?])
            }
            Certificate::UnReg(stake_credential, _) => {
                constr!(1, [constr!(0, [stake_credential])?])
            }
            Certificate::StakeDelegation(stake_credential, hash) => {
                constr!(2, [constr!(0, [stake_credential])?, hash])
            }
            Certificate::PoolRegistration(params) => {
                let PoolParams {
                    id,
                    vrf,
                    pledge: _,
                    cost: _,
                    margin: _,
                    reward_account: _,
                    owners: _,
                    relays: _,
                    metadata: _,
                } = params.as_ref();
                constr!(3, [id, vrf])
            }
            Certificate::PoolRetirement(hash, epoch) => constr!(4, [hash, epoch]),
            certificate => Err(PlutusDataError::unsupported_version(
                UnsupportedFeature::IllegalCertificate(format!("{certificate:?}")),
                V,
            )),
        }
    }
}

impl ToPlutusData<1> for MemoizedTransactionOutput {
    #[allow(clippy::wildcard_enum_match_arm)]
    fn to_plutus_data(&self) -> Result<PlutusData, PlutusDataError> {
        if matches!(self.datum, MemoizedDatum::Inline(..)) {
            return Err(PlutusDataError::unsupported_version(UnsupportedFeature::InlineDatums, 1));
        }

        constr_v1!(
            0,
            [
                self.address,
                self.value,
                match &self.datum {
                    MemoizedDatum::Hash(hash) => Some(*hash.as_ref()),
                    _ => None::<Hash<DATUM>>,
                },
            ]
        )
    }
}

impl<const V: u8> ToPlutusData<V> for PlutusMint<'_>
where
    PlutusVersion<V>: IsKnownPlutusVersion + IsPrePlutusVersion3,
{
    /// Serialize a `Mint` as PlutusData for PlutusV1 and PlutusV2.
    ///
    /// Notably, in PlutusV1 and PlutusV2, `Mint` must include a
    /// zero value lovelace asset
    fn to_plutus_data(&self) -> Result<PlutusData, PlutusDataError> {
        let mut mint =
            self.0.iter().map(|(policy, multiasset)| (policy.to_vec(), multiasset)).collect::<BTreeMap<_, _>>();

        let ada_bundle = BTreeMap::from([(Cow::Owned(EMPTY_ASSET_NAME), 0)]);
        mint.insert(vec![], &ada_bundle);

        <BTreeMap<_, _> as ToPlutusData<1>>::to_plutus_data(&mint)
    }
}

impl ToPlutusData<1> for PlutusWithdrawals {
    fn to_plutus_data(&self) -> Result<PlutusData, PlutusDataError> {
        <Vec<_> as ToPlutusData<1>>::to_plutus_data(&self.iter().collect::<Vec<_>>())
    }
}

impl ToPlutusData<1> for PlutusDatums<'_> {
    fn to_plutus_data(&self) -> Result<PlutusData, PlutusDataError> {
        <Vec<_> as ToPlutusData<1>>::to_plutus_data(&self.0.iter().collect::<Vec<_>>())
    }
}

// This test logic is basically 100% duplicated with v3. Should be able to simplify.
#[cfg(test)]
mod tests {
    use amaru_kernel::{PREPROD_ERA_HISTORY, PREPROD_GLOBAL_PARAMETERS, TimeRange, Transaction};
    use test_case::test_case;

    use super::{
        super::test_vectors::{self, TestVector},
        *,
    };

    const PLUTUS_VERSION: u8 = 1;

    macro_rules! fixture {
        ($title:literal) => {
            test_vectors::get_test_vector($title, PLUTUS_VERSION)
        };
    }

    #[test_case(fixture!("simple_send"); "simple send")]
    #[test_case(fixture!("mint"); "mint")]
    fn test_plutus_v1(test_vector: &TestVector) {
        // Ensure we're testing against the right Plutus version.
        // If not, we should fail early.
        assert_eq!(test_vector.meta.plutus_version, PLUTUS_VERSION);

        let transaction: Transaction = amaru_kernel::from_versioned_cbor_no_leftovers(
            &test_vector.input.transaction_bytes,
            amaru_kernel::PROTOCOL_VERSION_11,
        )
        .unwrap();

        let utxos = test_vector.input.utxo.clone().into();
        let tx_info = TxInfo::new(
            transaction.body(),
            transaction.witnesses().into_inner(),
            transaction.tx_id(),
            &utxos,
            TimeRange::new(
                transaction.body().validity_interval_start,
                transaction.body().validity_interval_end,
                &0.into(),
                // TODO: These should probably be encoded in the TestVector itself
                &PREPROD_ERA_HISTORY,
                &PREPROD_GLOBAL_PARAMETERS,
            )
            .unwrap(),
        )
        .unwrap();

        let produced_contexts = tx_info
            .redeemers
            .iter()
            .map(|(key, entry)| {
                let script_context = ScriptContext::new(&tx_info, key, entry);
                let plutus_data = amaru_kernel::to_versioned_cbor(
                    &<ScriptContext<'_> as ToPlutusData<1>>::to_plutus_data(&script_context)
                        .expect("failed to ScriptContext convert to PlutusData"),
                    amaru_kernel::PROTOCOL_VERSION_11,
                );

                hex::encode(plutus_data)
            })
            .collect::<Vec<_>>();

        let found_match = produced_contexts.iter().any(|context| context == &test_vector.expectations.script_context);

        assert!(
            found_match,
            "No redeemer produced the expected script context: {}\nProduced script contexts: {}",
            test_vector.expectations.script_context,
            produced_contexts.join("\n\n")
        );
    }
}
