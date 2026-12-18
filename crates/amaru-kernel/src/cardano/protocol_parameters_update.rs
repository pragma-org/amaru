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

use std::{
    fmt::{self, Write},
    num::NonZeroU32,
};

#[cfg(any(test, feature = "test-utils"))]
use proptest::{
    option,
    prelude::{Arbitrary, BoxedStrategy, Strategy, any},
};

use crate::{
    CostModels, DRepVotingThresholds, ExUnitPrices, ExUnits, Lovelace, MonetaryExpansionRate, PoolVotingThresholds,
    PositiveRationalNumber, RationalNumber, TreasuryExpansionRate, UnitRationalNumber, cbor,
};

#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ProtocolParamUpdate {
    pub minfee_a: Option<u64>,
    pub minfee_b: Option<u64>,
    pub max_block_body_size: Option<u32>,
    pub max_transaction_size: Option<u32>,
    pub max_block_header_size: Option<u16>,
    pub key_deposit: Option<Lovelace>,
    pub pool_deposit: Option<Lovelace>,
    pub maximum_epoch: Option<u32>,
    pub desired_number_of_stake_pools: Option<u16>,
    pub pool_pledge_influence: Option<RationalNumber>,
    pub monetary_expansion_rate: Option<MonetaryExpansionRate>,
    pub treasury_expansion_rate: Option<TreasuryExpansionRate>,
    pub min_pool_cost: Option<Lovelace>,
    pub ada_per_utxo_byte: Option<Lovelace>,
    pub cost_models_for_script_languages: Option<CostModels>,
    pub execution_costs: Option<ExUnitPrices>,
    pub max_tx_ex_units: Option<ExUnits>,
    pub max_block_ex_units: Option<ExUnits>,
    pub max_value_size: Option<u32>,
    pub collateral_percentage: Option<u16>,
    pub max_collateral_inputs: Option<u16>,
    pub pool_voting_thresholds: Option<PoolVotingThresholds>,
    pub drep_voting_thresholds: Option<DRepVotingThresholds>,
    pub min_committee_size: Option<u16>,
    pub committee_term_limit: Option<u32>,
    pub governance_action_validity_period: Option<u32>,
    pub governance_action_deposit: Option<Lovelace>,
    pub drep_deposit: Option<Lovelace>,
    pub drep_inactivity_period: Option<u32>,
    pub minfee_refscript_cost_per_byte: Option<RationalNumber>,
    /// Maximum total size of the reference scripts in a block.
    pub max_ref_script_size_per_block: Option<u32>,
    /// Maximum total size of the reference scripts in a transaction.
    pub max_ref_script_size_per_tx: Option<u32>,
    /// Size in bytes of a step in the cost of reference scripts.
    pub ref_script_cost_stride: Option<NonZeroU32>,
    /// Multiplier of the cost of reference scripts, from one step to the next.
    pub ref_script_cost_multiplier: Option<PositiveRationalNumber>,
    /// Maximum pledge leverage. A `None` inside means that there is no limit.
    pub max_pledge_leverage: Option<Option<RationalNumber>>,
    /// Minimum margin of a pool.
    pub min_pool_margin: Option<UnitRationalNumber>,
    /// Leios: length of the announcement period, in milliseconds.
    pub leios_announcement_period_ms: Option<u32>,
    /// Leios: length of the vote period, in milliseconds.
    pub leios_vote_period_ms: Option<u32>,
    /// Leios: length of the diffusion period, in milliseconds.
    pub leios_diffusion_period_ms: Option<u32>,
    /// Leios: size of the voting committee.
    pub leios_committee_size: Option<u16>,
    /// Leios: stake threshold for a quorum.
    pub leios_quorum_stake_threshold: Option<UnitRationalNumber>,
    /// Leios: maximum size of the references of an endorser block.
    pub max_endorser_block_references_size: Option<u32>,
    /// Leios: maximum size of the transactions of an endorser block.
    pub max_endorser_block_txs_size: Option<u32>,
    /// Leios: maximum execution units of an endorser block.
    pub max_endorser_block_ex_units: Option<ExUnits>,
    /// Leios: maximum size of the reference scripts of an endorser block.
    pub max_ref_script_size_per_endorser_block: Option<u32>,
    /// Peras: minimum age of a candidate block, in slots.
    pub peras_min_candidate_block_age_slots: Option<u32>,
    /// Peras: healing factor.
    pub peras_healing_factor: Option<PositiveRationalNumber>,
    /// Peras: boost of a certificate.
    pub peras_certificate_boost: Option<u16>,
    /// Peras: target size of the committee.
    pub peras_target_committee_size: Option<u16>,
    /// Peras: bootstrap round. A `None` inside means that there is none.
    pub peras_bootstrap_round: Option<Option<u32>>,
    /// Peras: safety margin of the quorum threshold.
    pub peras_quorum_threshold_safety_margin: Option<UnitRationalNumber>,
    /// Fee per byte of the multi-asset overhead in reference inputs.
    pub minfee_ref_input_multiasset_byte_overhead: Option<Lovelace>,
    /// Fee per byte of the data in reference inputs.
    pub minfee_ref_input_datum_byte: Option<Lovelace>,
}

// Keep the sparse map keys in one place for storage encoding and both decoding contexts.
macro_rules! protocol_parameter_fields {
    ($($key:literal => $field:ident),+ $(,)?) => {
        impl cbor::Encode<cbor::Storage> for ProtocolParamUpdate {
            fn encode<W: cbor::encode::Write>(
                &self,
                e: &mut cbor::Encoder<W>,
                ctx: &mut cbor::Storage,
            ) -> Result<(), cbor::encode::Error<W::Error>> {
                let len = 0 $(+ u64::from(self.$field.is_some()))+;
                e.map(len)?;
                $(amaru_minicbor_extra::encode_optional(e, ctx, $key, &self.$field)?;)+
                Ok(())
            }
        }

        /// This data type requires a [DecodingContext](crate::cbor::HasDecodingContext):
        /// - To decode data given a protocol version: as a parameter change in a transaction's proposal.
        /// - To decode data stored in the database: as part of a pending governance proposal.
        impl<'b, C: cbor::HasDecodingContext> cbor::Decode<'b, C> for ProtocolParamUpdate {
            fn decode(d: &mut cbor::Decoder<'b>, ctx: &mut C) -> Result<Self, cbor::decode::Error> {
                cbor::heterogeneous_map_unique_keys(
                    d,
                    ProtocolParamUpdate::default(),
                    |d| d.u64(),
                    |d, st, k| {
                        match k {
                            $($key if k < 34 || ctx.allows_dijkstra_parameters() => st.$field = Some(d.decode_with(ctx)?),)+
                            _ => {
                                let position = d.position();
                                let message = format!("unrecognised field key: {k}");
                                return Err(cbor::decode::Error::message(message).at(position));
                            }
                        }
                        Ok(())
                    },
                )
            }
        }
    };
}

protocol_parameter_fields! {
    0 => minfee_a,
    1 => minfee_b,
    2 => max_block_body_size,
    3 => max_transaction_size,
    4 => max_block_header_size,
    5 => key_deposit,
    6 => pool_deposit,
    7 => maximum_epoch,
    8 => desired_number_of_stake_pools,
    9 => pool_pledge_influence,
    10 => monetary_expansion_rate,
    11 => treasury_expansion_rate,
    16 => min_pool_cost,
    17 => ada_per_utxo_byte,
    18 => cost_models_for_script_languages,
    19 => execution_costs,
    20 => max_tx_ex_units,
    21 => max_block_ex_units,
    22 => max_value_size,
    23 => collateral_percentage,
    24 => max_collateral_inputs,
    25 => pool_voting_thresholds,
    26 => drep_voting_thresholds,
    27 => min_committee_size,
    28 => committee_term_limit,
    29 => governance_action_validity_period,
    30 => governance_action_deposit,
    31 => drep_deposit,
    32 => drep_inactivity_period,
    33 => minfee_refscript_cost_per_byte,
    34 => max_ref_script_size_per_block,
    35 => max_ref_script_size_per_tx,
    36 => ref_script_cost_stride,
    37 => ref_script_cost_multiplier,
    38 => max_pledge_leverage,
    39 => min_pool_margin,
    40 => leios_announcement_period_ms,
    41 => leios_vote_period_ms,
    42 => leios_diffusion_period_ms,
    43 => leios_committee_size,
    44 => leios_quorum_stake_threshold,
    45 => max_endorser_block_references_size,
    46 => max_endorser_block_txs_size,
    47 => max_endorser_block_ex_units,
    48 => max_ref_script_size_per_endorser_block,
    49 => peras_min_candidate_block_age_slots,
    50 => peras_healing_factor,
    51 => peras_certificate_boost,
    52 => peras_target_committee_size,
    53 => peras_bootstrap_round,
    54 => peras_quorum_threshold_safety_margin,
    55 => minfee_ref_input_multiasset_byte_overhead,
    56 => minfee_ref_input_datum_byte,
}

impl ProtocolParamUpdate {
    // Check whether the update contains any parameter that is considered part of the 'security group'.
    // Those parameters require approval from the SPO to be changed. Others are only in the hands of
    // DReps & Constitutional Committee.
    pub fn any_in_security_group(&self) -> bool {
        self.minfee_a.is_some()
            || self.minfee_b.is_some()
            || self.max_block_body_size.is_some()
            || self.max_block_header_size.is_some()
            || self.max_transaction_size.is_some()
            || self.ada_per_utxo_byte.is_some()
            || self.max_block_ex_units.is_some()
            || self.max_value_size.is_some()
            || self.governance_action_deposit.is_some()
            || self.minfee_refscript_cost_per_byte.is_some()
    }
}

pub fn display_protocol_parameters_update(update: &ProtocolParamUpdate, prefix: &str) -> Result<String, fmt::Error> {
    let mut s = String::new();

    fn push_opt<T: fmt::Display>(
        out: &mut String,
        is_first: &mut bool,
        prefix: &str,
        name: &str,
        v: &Option<T>,
    ) -> fmt::Result {
        if let Some(x) = v {
            if *is_first {
                *is_first = false;
            } else {
                writeln!(out)?;
            }
            write!(out, "{prefix}{name}={x}")?;
        }
        Ok(())
    }

    let mut is_first = true;

    push_opt(&mut s, &mut is_first, prefix, "minfee_a", &update.minfee_a)?;

    push_opt(&mut s, &mut is_first, prefix, "minfee_b", &update.minfee_b)?;

    push_opt(&mut s, &mut is_first, prefix, "max_block_body_size", &update.max_block_body_size)?;

    push_opt(&mut s, &mut is_first, prefix, "max_transaction_size", &update.max_transaction_size)?;

    push_opt(&mut s, &mut is_first, prefix, "max_block_header_size", &update.max_block_header_size)?;

    push_opt(&mut s, &mut is_first, prefix, "key_deposit", &update.key_deposit)?;

    push_opt(&mut s, &mut is_first, prefix, "pool_deposit", &update.pool_deposit)?;

    push_opt(&mut s, &mut is_first, prefix, "maximum_epoch", &update.maximum_epoch)?;

    push_opt(&mut s, &mut is_first, prefix, "desired_number_of_stake_pools", &update.desired_number_of_stake_pools)?;

    push_opt(&mut s, &mut is_first, prefix, "pool_pledge_influence", &update.pool_pledge_influence)?;

    push_opt(&mut s, &mut is_first, prefix, "monetary_expansion_rate", &update.monetary_expansion_rate)?;

    push_opt(&mut s, &mut is_first, prefix, "treasury_expansion_rate", &update.treasury_expansion_rate)?;

    push_opt(&mut s, &mut is_first, prefix, "min_pool_cost", &update.min_pool_cost)?;

    push_opt(&mut s, &mut is_first, prefix, "lovelace_per_utxo_byte", &update.ada_per_utxo_byte)?;

    // If you don’t want to expand cost models, just mark them as set.
    let cost_models = update.cost_models_for_script_languages.as_ref().map(|cost_models| {
        let mut languages = vec![];
        if cost_models.plutus_v1.is_some() {
            languages.push("v1");
        }
        if cost_models.plutus_v2.is_some() {
            languages.push("v2");
        }
        if cost_models.plutus_v3.is_some() {
            languages.push("v3");
        }
        languages.join(", ")
    });
    push_opt(&mut s, &mut is_first, prefix, "cost_models", &cost_models)?;

    push_opt(&mut s, &mut is_first, prefix, "execution_costs", &update.execution_costs)?;

    push_opt(&mut s, &mut is_first, prefix, "max_tx_ex_units", &update.max_tx_ex_units)?;

    push_opt(&mut s, &mut is_first, prefix, "max_block_ex_units", &update.max_block_ex_units)?;

    push_opt(&mut s, &mut is_first, prefix, "max_value_size", &update.max_value_size)?;

    push_opt(&mut s, &mut is_first, prefix, "collateral_percentage", &update.collateral_percentage)?;

    push_opt(&mut s, &mut is_first, prefix, "max_collateral_inputs", &update.max_collateral_inputs)?;

    let pool_voting = update.pool_voting_thresholds.as_ref().map(|v| {
        format!(
            "\n{p}  ├─ committee (normal)         {cn}\
             \n{p}  ├─ committee (no confidence)  {cc}\
             \n{p}  ├─ motion of no confidence    {mnc}\
             \n{p}  ├─ hard fork                  {hfi}\
             \n{p}  └─ protocol params (security) {svt}",
            p = prefix,
            cn = v.committee_normal,
            cc = v.committee_no_confidence,
            mnc = v.motion_no_confidence,
            hfi = v.hard_fork_initiation,
            svt = v.security_voting_threshold,
        )
    });
    push_opt(&mut s, &mut is_first, prefix, "pool_voting_thresholds", &pool_voting)?;

    let drep_voting = update.drep_voting_thresholds.as_ref().map(|v| {
        format!(
            "\n{p}  ├─ committee (normal)           {cn}\
             \n{p}  ├─ committee (no confidence)    {cc}\
             \n{p}  ├─ motion of no confidence      {mnc}\
             \n{p}  ├─ treasury withdrawal          {tw}\
             \n{p}  ├─ constitution                 {uc}\
             \n{p}  ├─ protocol params (network)    {ppn}\
             \n{p}  ├─ protocol params (economic)   {ppe}\
             \n{p}  ├─ protocol params (technical)  {ppt}\
             \n{p}  ├─ protocol params (governance) {ppg}\
             \n{p}  └─ hard fork                    {hfi}",
            p = prefix,
            cn = v.committee_normal,
            cc = v.committee_no_confidence,
            mnc = v.motion_no_confidence,
            tw = v.treasury_withdrawal,
            uc = v.update_constitution,
            ppn = v.pp_network_group,
            ppe = v.pp_economic_group,
            ppt = v.pp_technical_group,
            ppg = v.pp_governance_group,
            hfi = v.hard_fork_initiation,
        )
    });

    push_opt(&mut s, &mut is_first, prefix, "drep_voting_thresholds", &drep_voting)?;

    push_opt(&mut s, &mut is_first, prefix, "min_committee_size", &update.min_committee_size)?;

    push_opt(&mut s, &mut is_first, prefix, "committee_term_limit", &update.committee_term_limit)?;

    push_opt(
        &mut s,
        &mut is_first,
        prefix,
        "governance_action_validity_period",
        &update.governance_action_validity_period,
    )?;

    push_opt(&mut s, &mut is_first, prefix, "governance_action_deposit", &update.governance_action_deposit)?;

    push_opt(&mut s, &mut is_first, prefix, "drep_deposit", &update.drep_deposit)?;

    push_opt(&mut s, &mut is_first, prefix, "drep_inactivity_period", &update.drep_inactivity_period)?;

    push_opt(&mut s, &mut is_first, prefix, "minfee_refscript_cost_per_byte", &update.minfee_refscript_cost_per_byte)?;

    Ok(s)
}

#[cfg(any(test, feature = "test-utils"))]
impl Arbitrary for ProtocolParamUpdate {
    type Parameters = ();
    type Strategy = BoxedStrategy<Self>;

    fn arbitrary_with(_: Self::Parameters) -> Self::Strategy {
        let network = (
            option::of(any::<u32>()),
            option::of(any::<u32>()),
            option::of(any::<u16>()),
            option::of(any::<u32>()),
            option::of(any::<ExUnits>()),
            option::of(any::<ExUnits>()),
            option::of(any::<u16>()),
        );
        let economic = (
            option::of(any::<u64>()),
            option::of(any::<u64>()),
            option::of(any::<Lovelace>()),
            option::of(any::<Lovelace>()),
            option::of(any::<MonetaryExpansionRate>()),
            option::of(any::<TreasuryExpansionRate>()),
            option::of(any::<Lovelace>()),
            option::of(any::<Lovelace>()),
            option::of(any::<ExUnitPrices>()),
            option::of(any::<RationalNumber>()),
        );
        let technical = (
            option::of(any::<u32>()),
            option::of(any::<u16>()),
            option::of(any::<RationalNumber>()),
            option::of(any::<u16>()),
            option::of(any::<CostModels>()),
        );
        let governance = (
            option::of(any::<PoolVotingThresholds>()),
            option::of(any::<DRepVotingThresholds>()),
            option::of(any::<u16>()),
            option::of(any::<u32>()),
            option::of(any::<u32>()),
            option::of(any::<Lovelace>()),
            option::of(any::<Lovelace>()),
            option::of(any::<u32>()),
        );

        (network, economic, technical, governance)
            .prop_map(|(network, economic, technical, governance)| {
                let (
                    max_block_body_size,
                    max_transaction_size,
                    max_block_header_size,
                    max_value_size,
                    max_tx_ex_units,
                    max_block_ex_units,
                    max_collateral_inputs,
                ) = network;
                let (
                    minfee_a,
                    minfee_b,
                    key_deposit,
                    pool_deposit,
                    monetary_expansion_rate,
                    treasury_expansion_rate,
                    min_pool_cost,
                    ada_per_utxo_byte,
                    execution_costs,
                    minfee_refscript_cost_per_byte,
                ) = economic;
                let (
                    maximum_epoch,
                    desired_number_of_stake_pools,
                    pool_pledge_influence,
                    collateral_percentage,
                    cost_models_for_script_languages,
                ) = technical;
                let (
                    pool_voting_thresholds,
                    drep_voting_thresholds,
                    min_committee_size,
                    committee_term_limit,
                    governance_action_validity_period,
                    governance_action_deposit,
                    drep_deposit,
                    drep_inactivity_period,
                ) = governance;

                ProtocolParamUpdate {
                    minfee_a,
                    minfee_b,
                    max_block_body_size,
                    max_transaction_size,
                    max_block_header_size,
                    key_deposit,
                    pool_deposit,
                    maximum_epoch,
                    desired_number_of_stake_pools,
                    pool_pledge_influence,
                    monetary_expansion_rate,
                    treasury_expansion_rate,
                    min_pool_cost,
                    ada_per_utxo_byte,
                    cost_models_for_script_languages,
                    execution_costs,
                    max_tx_ex_units,
                    max_block_ex_units,
                    max_value_size,
                    collateral_percentage,
                    max_collateral_inputs,
                    pool_voting_thresholds,
                    drep_voting_thresholds,
                    min_committee_size,
                    committee_term_limit,
                    governance_action_validity_period,
                    governance_action_deposit,
                    drep_deposit,
                    drep_inactivity_period,
                    minfee_refscript_cost_per_byte,
                    ..Default::default()
                }
            })
            .boxed()
    }
}

#[cfg(test)]
mod tests {
    use test_case::test_case;

    use super::*;
    use crate::{BytesExt, ToStoredCbor};

    #[test]
    fn stored_update_preserves_sparse_keys_and_cost_models() {
        let update = ProtocolParamUpdate {
            minfee_a: Some(10),
            cost_models_for_script_languages: Some(CostModels {
                plutus_v1: Some(vec![1, -1]),
                ..CostModels::default()
            }),
            drep_deposit: Some(42),
            ..ProtocolParamUpdate::default()
        };
        // {0: 10, 18: {0: [1, -1]}, 31: 42}
        let bytes = hex::decode("a3000a12a100820120181f182a").unwrap();
        assert_eq!(update.encode_stored_default(), bytes);
        let decoded: ProtocolParamUpdate = bytes.decode_stored_default_no_leftovers().unwrap();
        assert_eq!(decoded, update);
    }

    /// The ledger reads this map with `decodeSparseKeyed`, which fails on a key it does not know
    /// and on a key it has already seen. Keys 12 to 15 were never assigned, so they are unknown.
    #[test_case("a0"                  => matches Ok(_)  ; "no update at all")]
    #[test_case("a1000a"              => matches Ok(_)  ; "one known key")]
    #[test_case("a2000a010b"          => matches Ok(_)  ; "two distinct known keys")]
    #[test_case("a2000a000b"          => matches Err(_) ; "the same key twice")]
    #[test_case("a10c0a"              => matches Err(_) ; "key 12, never assigned")]
    #[test_case("a118630a"            => matches Err(_) ; "a key beyond the last one")]
    #[test_case("a2000a18630a"        => matches Err(_) ; "a known key and an unknown one")]
    fn decode_rejects_unknown_and_duplicate_keys(input: &str) -> Result<ProtocolParamUpdate, cbor::decode::Error> {
        hex::decode(input).unwrap().decode_versioned_default_no_leftovers()
    }
    /// Keys 34 to 56 exist from protocol version 12.
    #[test_case("a118220a"               ; "key 34, maximum reference script size per block")]
    #[test_case("a11826d81e820101"     ; "key 38, a maximum pledge leverage")]
    #[test_case("a11826f6"               ; "key 38, no maximum pledge leverage")]
    #[test_case("a11835f6"               ; "key 53, no bootstrap round")]
    fn new_parameters_need_protocol_version_12(input: &str) {
        let bytes = hex::decode(input).unwrap();
        let version = crate::protocol_version::PROTOCOL_VERSION_11;
        assert!(bytes.decode_versioned_no_leftovers::<ProtocolParamUpdate>(&version).is_err());

        let version = crate::PROTOCOL_VERSION_12;
        let update: ProtocolParamUpdate = bytes.decode_versioned_no_leftovers(&version).unwrap();
        assert_eq!(update.encode_stored_default(), bytes, "the update is not written as it was read");
        assert_eq!(bytes.decode_stored_default_no_leftovers::<ProtocolParamUpdate>().unwrap(), update);
    }

    #[test_case("a11824 00"                 ; "a stride of zero")]
    #[test_case("a11825d81e820001"          ; "a multiplier with a zero numerator")]
    #[test_case("a1182b1a00010000"          ; "a committee size above 16 bits")]
    fn invalid_new_parameters_are_rejected(input: &str) {
        let bytes = hex::decode(input.replace(' ', "")).unwrap();
        let version = crate::PROTOCOL_VERSION_12;
        assert!(bytes.decode_versioned_no_leftovers::<ProtocolParamUpdate>(&version).is_err());
    }
}
