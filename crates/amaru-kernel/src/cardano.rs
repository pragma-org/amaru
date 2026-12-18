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

pub mod account;
pub mod address;
pub mod anchor;
pub mod asset_name;
pub mod auxiliary_data;
pub mod ballot;
pub mod ballot_id;
pub mod block;
pub mod block_body_builder;
pub mod block_body_constraints;
pub mod block_body_parts;
pub mod block_height;
pub mod bootstrap_witness;
pub mod bytes;
pub mod certificate;
pub mod certificate_pointer;
pub mod certificates;
pub mod chain_code;
pub mod collateral;
pub mod consensus_parameters;
pub mod constitution;
pub mod constitutional_committee;
pub mod constitutional_committee_member_status;
pub mod constitutional_committee_status;
pub mod constitutional_committee_update;
pub mod conway_block;
pub mod conway_block_body_builder;
pub mod conway_header_body;
pub mod cost_model;
pub mod cost_models;
pub mod credential;
pub mod credential_kind;
pub mod dijkstra_block;
pub mod dijkstra_block_body_builder;
pub mod dijkstra_header_body;
pub mod drep;
pub mod drep_registration;
pub mod drep_state;
pub mod drep_voting_thresholds;
pub mod ed25519_signature;
pub mod epoch;
pub mod era_bound;
pub mod era_history;
pub mod era_name;
pub mod era_params;
pub mod era_summary;
pub mod ex_units;
pub mod ex_units_prices;
pub mod fee;
pub mod fixed_bytes;
pub mod global_parameters;
pub mod governance_action;
pub mod hash;
pub mod header;
pub mod header_body;
pub mod header_version_info;
pub mod int;
pub mod kes_period;
pub mod language_view;
pub mod lovelace;
pub mod max_bytes;
pub mod max_string;
pub mod memoized;
pub mod mempool_transaction;
pub mod metadatum;
pub mod monetary_expansion_rate;
pub mod multiasset;
pub mod native_script;
pub mod network;
pub mod network_block;
pub mod network_magic;
pub mod network_name;
pub mod network_point;
pub mod network_tip;
pub mod non_zero_int;
pub mod nonce;
pub mod operational_cert;
pub mod orphan_proposal;
pub mod output_reference;
pub mod peer;
pub mod plutus_data;
pub mod plutus_script;
pub mod plutus_version;
pub mod point;
pub mod pool_id;
pub mod pool_metadata;
pub mod pool_params;
pub mod pool_voting_thresholds;
pub mod positive_coin;
pub mod positive_rational_number;
pub mod pots;
pub mod proposal;
pub mod proposal_enum;
pub mod proposal_id;
pub mod proposal_pointer;
pub mod proposal_slim;
pub mod proposal_state;
pub mod proposals;
pub mod proposals_roots;
pub mod protocol_parameters;
pub mod protocol_parameters_update;
pub mod protocol_version;
pub mod ratification_status;
pub mod rational_number;
pub mod raw_block;
pub mod redeemer;
pub mod redeemer_key;
pub mod redeemer_tag;
pub mod redeemer_value;
pub mod redeemers;
pub mod reference_inputs;
pub mod relay;
pub mod required_script;
pub mod required_signers;
pub mod reward;
pub mod reward_account;
pub mod reward_kind;
pub mod script_context;
pub mod script_info;
pub mod script_integrity_data;
pub mod slot;
pub mod software_tag;
pub mod stake_entry;
pub mod time_range;
pub mod transaction;
pub mod transaction_body;
pub mod transaction_id;
pub mod transaction_input;
pub mod transaction_pointer;
pub mod transaction_ref;
pub mod treasury_delta;
pub mod treasury_expansion_rate;
pub mod tx_info;
pub mod unit_rational_number;
pub mod utxos;
pub mod validity_interval;
pub mod value;
pub mod verification_key;
pub mod verification_key_witness;
pub mod vote;
pub mod voter;
pub mod voter_kind;
pub mod voting_procedure;
pub mod voting_procedures;
pub mod vrf_cert;
pub mod withdrawals;
pub mod witness_set;

#[cfg(test)]
mod tests {
    mod storage_roundtrip;
}
