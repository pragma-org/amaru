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
    protocol_version::PROTOCOL_VERSION_12,
};

#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize, cbor::Encode)]
#[cbor(context_bound = "crate::cbor::HasProtocolVersion")]
#[cbor(map)]
pub struct ProtocolParamUpdate {
    #[n(0)]
    pub minfee_a: Option<u64>,
    #[n(1)]
    pub minfee_b: Option<u64>,
    #[n(2)]
    pub max_block_body_size: Option<u32>,
    #[n(3)]
    pub max_transaction_size: Option<u32>,
    #[n(4)]
    pub max_block_header_size: Option<u16>,
    #[n(5)]
    pub key_deposit: Option<Lovelace>,
    #[n(6)]
    pub pool_deposit: Option<Lovelace>,
    #[n(7)]
    pub maximum_epoch: Option<u32>,
    #[n(8)]
    pub desired_number_of_stake_pools: Option<u16>,
    #[n(9)]
    pub pool_pledge_influence: Option<RationalNumber>,
    #[n(10)]
    pub monetary_expansion_rate: Option<MonetaryExpansionRate>,
    #[n(11)]
    pub treasury_expansion_rate: Option<TreasuryExpansionRate>,
    #[n(16)]
    pub min_pool_cost: Option<Lovelace>,
    #[n(17)]
    pub ada_per_utxo_byte: Option<Lovelace>,
    #[n(18)]
    pub cost_models_for_script_languages: Option<CostModels>,
    #[n(19)]
    pub execution_costs: Option<ExUnitPrices>,
    #[n(20)]
    pub max_tx_ex_units: Option<ExUnits>,
    #[n(21)]
    pub max_block_ex_units: Option<ExUnits>,
    #[n(22)]
    pub max_value_size: Option<u32>,
    #[n(23)]
    pub collateral_percentage: Option<u16>,
    #[n(24)]
    pub max_collateral_inputs: Option<u16>,
    #[n(25)]
    pub pool_voting_thresholds: Option<PoolVotingThresholds>,
    #[n(26)]
    pub drep_voting_thresholds: Option<DRepVotingThresholds>,
    #[n(27)]
    pub min_committee_size: Option<u16>,
    #[n(28)]
    pub committee_term_limit: Option<u32>,
    #[n(29)]
    pub governance_action_validity_period: Option<u32>,
    #[n(30)]
    pub governance_action_deposit: Option<Lovelace>,
    #[n(31)]
    pub drep_deposit: Option<Lovelace>,
    #[n(32)]
    pub drep_inactivity_period: Option<u32>,
    #[n(33)]
    pub minfee_refscript_cost_per_byte: Option<RationalNumber>,
    /// Maximum total size of the reference scripts in a block.
    #[n(34)]
    pub max_ref_script_size_per_block: Option<u32>,
    /// Maximum total size of the reference scripts in a transaction.
    #[n(35)]
    pub max_ref_script_size_per_tx: Option<u32>,
    /// Size in bytes of a step in the cost of reference scripts.
    #[n(36)]
    pub ref_script_cost_stride: Option<NonZeroU32>,
    /// Multiplier of the cost of reference scripts, from one step to the next.
    #[n(37)]
    pub ref_script_cost_multiplier: Option<PositiveRationalNumber>,
    /// Maximum pledge leverage. A `None` inside means that there is no limit.
    #[n(38)]
    pub max_pledge_leverage: Option<Option<RationalNumber>>,
    /// Minimum margin of a pool.
    #[n(39)]
    pub min_pool_margin: Option<UnitRationalNumber>,
    /// Leios: length of the announcement period, in milliseconds.
    #[n(40)]
    pub leios_announcement_period_ms: Option<u32>,
    /// Leios: length of the vote period, in milliseconds.
    #[n(41)]
    pub leios_vote_period_ms: Option<u32>,
    /// Leios: length of the diffusion period, in milliseconds.
    #[n(42)]
    pub leios_diffusion_period_ms: Option<u32>,
    /// Leios: size of the voting committee.
    #[n(43)]
    pub leios_committee_size: Option<u16>,
    /// Leios: stake threshold for a quorum.
    #[n(44)]
    pub leios_quorum_stake_threshold: Option<UnitRationalNumber>,
    /// Leios: maximum size of the references of an endorser block.
    #[n(45)]
    pub max_endorser_block_references_size: Option<u32>,
    /// Leios: maximum size of the transactions of an endorser block.
    #[n(46)]
    pub max_endorser_block_txs_size: Option<u32>,
    /// Leios: maximum execution units of an endorser block.
    #[n(47)]
    pub max_endorser_block_ex_units: Option<ExUnits>,
    /// Leios: maximum size of the reference scripts of an endorser block.
    #[n(48)]
    pub max_ref_script_size_per_endorser_block: Option<u32>,
    /// Peras: minimum age of a candidate block, in slots.
    #[n(49)]
    pub peras_min_candidate_block_age_slots: Option<u32>,
    /// Peras: healing factor.
    #[n(50)]
    pub peras_healing_factor: Option<PositiveRationalNumber>,
    /// Peras: boost of a certificate.
    #[n(51)]
    pub peras_certificate_boost: Option<u16>,
    /// Peras: target size of the committee.
    #[n(52)]
    pub peras_target_committee_size: Option<u16>,
    /// Peras: bootstrap round. A `None` inside means that there is none.
    #[n(53)]
    pub peras_bootstrap_round: Option<Option<u32>>,
    /// Peras: safety margin of the quorum threshold.
    #[n(54)]
    pub peras_quorum_threshold_safety_margin: Option<UnitRationalNumber>,
    /// Fee per byte of the multi-asset overhead in reference inputs.
    #[n(55)]
    pub minfee_ref_input_multiasset_byte_overhead: Option<Lovelace>,
    /// Fee per byte of the data in reference inputs.
    #[n(56)]
    pub minfee_ref_input_datum_byte: Option<Lovelace>,
}

impl<'b, C: cbor::HasProtocolVersion> cbor::Decode<'b, C> for ProtocolParamUpdate {
    fn decode(d: &mut cbor::Decoder<'b>, ctx: &mut C) -> Result<Self, cbor::decode::Error> {
        cbor::heterogeneous_map_unique_keys(
            d,
            ProtocolParamUpdate::default(),
            |d| d.u64(),
            |d, st, k| {
                match k {
                    0 => st.minfee_a = Some(d.decode_with(ctx)?),
                    1 => st.minfee_b = Some(d.decode_with(ctx)?),
                    2 => st.max_block_body_size = Some(d.decode_with(ctx)?),
                    3 => st.max_transaction_size = Some(d.decode_with(ctx)?),
                    4 => st.max_block_header_size = Some(d.decode_with(ctx)?),
                    5 => st.key_deposit = Some(d.decode_with(ctx)?),
                    6 => st.pool_deposit = Some(d.decode_with(ctx)?),
                    7 => st.maximum_epoch = Some(d.decode_with(ctx)?),
                    8 => st.desired_number_of_stake_pools = Some(d.decode_with(ctx)?),
                    9 => st.pool_pledge_influence = Some(d.decode_with(ctx)?),
                    10 => st.monetary_expansion_rate = Some(d.decode_with(ctx)?),
                    11 => st.treasury_expansion_rate = Some(d.decode_with(ctx)?),
                    16 => st.min_pool_cost = Some(d.decode_with(ctx)?),
                    17 => st.ada_per_utxo_byte = Some(d.decode_with(ctx)?),
                    18 => st.cost_models_for_script_languages = Some(d.decode_with(ctx)?),
                    19 => st.execution_costs = Some(d.decode_with(ctx)?),
                    20 => st.max_tx_ex_units = Some(d.decode_with(ctx)?),
                    21 => st.max_block_ex_units = Some(d.decode_with(ctx)?),
                    22 => st.max_value_size = Some(d.decode_with(ctx)?),
                    23 => st.collateral_percentage = Some(d.decode_with(ctx)?),
                    24 => st.max_collateral_inputs = Some(d.decode_with(ctx)?),
                    25 => st.pool_voting_thresholds = Some(d.decode_with(ctx)?),
                    26 => st.drep_voting_thresholds = Some(d.decode_with(ctx)?),
                    27 => st.min_committee_size = Some(d.decode_with(ctx)?),
                    28 => st.committee_term_limit = Some(d.decode_with(ctx)?),
                    29 => st.governance_action_validity_period = Some(d.decode_with(ctx)?),
                    30 => st.governance_action_deposit = Some(d.decode_with(ctx)?),
                    31 => st.drep_deposit = Some(d.decode_with(ctx)?),
                    32 => st.drep_inactivity_period = Some(d.decode_with(ctx)?),
                    33 => st.minfee_refscript_cost_per_byte = Some(d.decode_with(ctx)?),
                    34 if ctx.protocol_version() >= PROTOCOL_VERSION_12 => {
                        st.max_ref_script_size_per_block = Some(d.decode_with(ctx)?)
                    }
                    35 if ctx.protocol_version() >= PROTOCOL_VERSION_12 => {
                        st.max_ref_script_size_per_tx = Some(d.decode_with(ctx)?)
                    }
                    36 if ctx.protocol_version() >= PROTOCOL_VERSION_12 => {
                        st.ref_script_cost_stride = Some(d.decode_with(ctx)?)
                    }
                    37 if ctx.protocol_version() >= PROTOCOL_VERSION_12 => {
                        st.ref_script_cost_multiplier = Some(d.decode_with(ctx)?)
                    }
                    38 if ctx.protocol_version() >= PROTOCOL_VERSION_12 => {
                        st.max_pledge_leverage = Some(d.decode_with(ctx)?)
                    }
                    39 if ctx.protocol_version() >= PROTOCOL_VERSION_12 => {
                        st.min_pool_margin = Some(d.decode_with(ctx)?)
                    }
                    40 if ctx.protocol_version() >= PROTOCOL_VERSION_12 => {
                        st.leios_announcement_period_ms = Some(d.decode_with(ctx)?)
                    }
                    41 if ctx.protocol_version() >= PROTOCOL_VERSION_12 => {
                        st.leios_vote_period_ms = Some(d.decode_with(ctx)?)
                    }
                    42 if ctx.protocol_version() >= PROTOCOL_VERSION_12 => {
                        st.leios_diffusion_period_ms = Some(d.decode_with(ctx)?)
                    }
                    43 if ctx.protocol_version() >= PROTOCOL_VERSION_12 => {
                        st.leios_committee_size = Some(d.decode_with(ctx)?)
                    }
                    44 if ctx.protocol_version() >= PROTOCOL_VERSION_12 => {
                        st.leios_quorum_stake_threshold = Some(d.decode_with(ctx)?)
                    }
                    45 if ctx.protocol_version() >= PROTOCOL_VERSION_12 => {
                        st.max_endorser_block_references_size = Some(d.decode_with(ctx)?)
                    }
                    46 if ctx.protocol_version() >= PROTOCOL_VERSION_12 => {
                        st.max_endorser_block_txs_size = Some(d.decode_with(ctx)?)
                    }
                    47 if ctx.protocol_version() >= PROTOCOL_VERSION_12 => {
                        st.max_endorser_block_ex_units = Some(d.decode_with(ctx)?)
                    }
                    48 if ctx.protocol_version() >= PROTOCOL_VERSION_12 => {
                        st.max_ref_script_size_per_endorser_block = Some(d.decode_with(ctx)?)
                    }
                    49 if ctx.protocol_version() >= PROTOCOL_VERSION_12 => {
                        st.peras_min_candidate_block_age_slots = Some(d.decode_with(ctx)?)
                    }
                    50 if ctx.protocol_version() >= PROTOCOL_VERSION_12 => {
                        st.peras_healing_factor = Some(d.decode_with(ctx)?)
                    }
                    51 if ctx.protocol_version() >= PROTOCOL_VERSION_12 => {
                        st.peras_certificate_boost = Some(d.decode_with(ctx)?)
                    }
                    52 if ctx.protocol_version() >= PROTOCOL_VERSION_12 => {
                        st.peras_target_committee_size = Some(d.decode_with(ctx)?)
                    }
                    53 if ctx.protocol_version() >= PROTOCOL_VERSION_12 => {
                        st.peras_bootstrap_round = Some(d.decode_with(ctx)?)
                    }
                    54 if ctx.protocol_version() >= PROTOCOL_VERSION_12 => {
                        st.peras_quorum_threshold_safety_margin = Some(d.decode_with(ctx)?)
                    }
                    55 if ctx.protocol_version() >= PROTOCOL_VERSION_12 => {
                        st.minfee_ref_input_multiasset_byte_overhead = Some(d.decode_with(ctx)?)
                    }
                    56 if ctx.protocol_version() >= PROTOCOL_VERSION_12 => {
                        st.minfee_ref_input_datum_byte = Some(d.decode_with(ctx)?)
                    }
                    _ => {
                        let position = d.position();
                        return Err(cbor::decode::Error::message(format!("unrecognised field key: {k}")).at(position));
                    }
                };

                Ok(())
            },
        )
    }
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
                    // The parameters of version 12 are only decoded from that version on.
                    ..ProtocolParamUpdate::default()
                }
            })
            .boxed()
    }
}

#[cfg(test)]
mod tests {
    use test_case::test_case;

    use super::*;
    use crate::{from_cbor_no_leftovers, protocol_version::PROTOCOL_VERSION_12};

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
        from_cbor_no_leftovers(&hex::decode(input).unwrap())
    }

    /// Keys 34 to 56 exist from protocol version 12.
    #[test_case("a118220a"               ; "key 34, maximum reference script size per block")]
    #[test_case("a11826d81e820101"     ; "key 38, a maximum pledge leverage")]
    #[test_case("a11826f6"               ; "key 38, no maximum pledge leverage")]
    #[test_case("a11835f6"               ; "key 53, no bootstrap round")]
    fn new_parameters_need_protocol_version_12(input: &str) {
        let bytes = hex::decode(input.split(' ').next().unwrap()).unwrap();
        let mut version = crate::protocol_version::PROTOCOL_VERSION_11;
        assert!(cbor::from_cbor_no_leftovers_with::<_, ProtocolParamUpdate>(&bytes, &mut version).is_err());

        let mut version = PROTOCOL_VERSION_12;
        let update: ProtocolParamUpdate = cbor::from_cbor_no_leftovers_with(&bytes, &mut version).unwrap();
        assert_eq!(cbor::to_cbor_with(&update, &mut version), bytes, "the update is not written as it was read");
    }

    #[test_case("a11824 00"                 ; "a stride of zero")]
    #[test_case("a11825d81e820001"          ; "a multiplier with a zero numerator")]
    #[test_case("a1182b1a00010000"          ; "a committee size above 16 bits")]
    fn invalid_new_parameters_are_rejected(input: &str) {
        let bytes = hex::decode(input.replace(' ', "")).unwrap();
        let mut version = PROTOCOL_VERSION_12;
        assert!(cbor::from_cbor_no_leftovers_with::<_, ProtocolParamUpdate>(&bytes, &mut version).is_err());
    }
}
