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

use std::{collections::BTreeSet, path::Path};

use amaru_kernel::{
    Address, Anchor, AssetName, AuxiliaryData, BlockBody, BlockHeight, BlockTransaction, BootstrapWitness, Certificate,
    Certificates, Constitution, CostModels, Credential, DRep, DRepVotingThresholds, EbReferencesAnnouncement,
    Ed25519Signature, Epoch, ExUnitPrices, ExUnits, GovernanceAction, Hash, Header, HeaderBody, HeaderVersionInfo,
    InlineData, KesPeriod, Lovelace, MajorProtocolVersion, MaxString128, MemoizedDatum, MemoizedPlutusData,
    MemoizedScript, MemoizedTransactionOutput, Metadatum, Mint, Multiasset, NativeScript, Network, NonZeroInt,
    OperationalCert, PlutusData, PlutusScript, PlutusVersion, PoolId, PoolMetadata, PoolVotingThresholds, PositiveCoin,
    Proposal, ProposalId, Proposals, ProtocolParamUpdate, ProtocolVersion, RationalNumber, Redeemer, Redeemers, Relay,
    RewardAccount, Slot, Transaction, TransactionBody, TransactionId, TransactionInput, UnitRationalNumber, Value,
    VerificationKey, VerificationKeyWitness, Vote, Voter, VotingProcedure, WitnessSet,
    cardano::{
        plutus_data::{BigInt, BoundedBytes, Constr},
        relay::{IPv4, IPv6},
        voting_procedures::VotingProcedures,
        withdrawals::Withdrawals,
    },
    hash::size,
};

use crate::{
    RoundTrip, TestConfiguration, TestResults, normalize_rule_name, read_directory, round_trip, round_trip_block,
    round_trip_decode_stored_encode_versioned, round_trip_decode_with_no_context_encode_versioned,
    round_trip_versioned,
};

/// List of rules the corpus carries, and the round-trip function to use for each.
/// The round-trip function decodes a sample and re-encodes it, returning the re-encoded bytes.
/// The suite normalizes and compares those bytes against the expected bytes in the corpus.
pub const RULES: &[(&str, RoundTrip)] = &[
    ("constr-plutus-data", round_trip_versioned::<Constr<PlutusData>>),
    ("multiasset-positive-coin", round_trip_versioned::<Multiasset<PositiveCoin>>),
    ("addr-keyhash", round_trip_versioned::<Hash<{ size::KEY }>>),
    ("address", round_trip_versioned::<Address>),
    ("alonzo-transaction-output", round_trip_versioned::<MemoizedTransactionOutput>),
    ("anchor", round_trip_decode_stored_encode_versioned::<Anchor>),
    ("asset-name", round_trip_versioned::<AssetName>),
    ("auxiliary-data", round_trip_versioned::<AuxiliaryData>),
    ("auxiliary-data-array", round_trip_versioned::<AuxiliaryData>),
    ("auxiliary-data-hash", round_trip_versioned::<Hash<{ AuxiliaryData::HASH_SIZE }>>),
    ("auxiliary-data-map", round_trip_versioned::<AuxiliaryData>),
    ("auxiliary-scripts", round_trip_versioned::<Vec<NativeScript>>),
    ("babbage-transaction-output", round_trip_versioned::<MemoizedTransactionOutput>),
    ("big-int", round_trip_decode_with_no_context_encode_versioned::<BigInt>),
    ("block", round_trip_block),
    ("header-version-info", round_trip_versioned::<HeaderVersionInfo>),
    ("eb-references-announcement", round_trip_versioned::<EbReferencesAnnouncement>),
    ("block-transaction", round_trip_versioned::<BlockTransaction>),
    ("block-body", round_trip_versioned::<BlockBody>),
    ("block-number", round_trip_decode_with_no_context_encode_versioned::<BlockHeight>),
    ("bootstrap-witness", round_trip_versioned::<BootstrapWitness>),
    ("bounded-bytes", round_trip_decode_with_no_context_encode_versioned::<BoundedBytes>),
    ("certificate", round_trip_decode_stored_encode_versioned::<Certificate>),
    ("certificates", round_trip_decode_stored_encode_versioned::<Certificates>),
    ("coin", round_trip_versioned::<Lovelace>),
    ("committee-cold-credential", round_trip_decode_stored_encode_versioned::<Credential>),
    ("committee-hot-credential", round_trip_decode_stored_encode_versioned::<Credential>),
    ("constitution", round_trip_decode_stored_encode_versioned::<Constitution>),
    ("cost-models", round_trip_decode_stored_encode_versioned::<CostModels>),
    ("credential", round_trip_decode_stored_encode_versioned::<Credential>),
    ("data", round_trip_decode_stored_encode_versioned::<InlineData>),
    ("datum-option", round_trip_versioned::<MemoizedDatum>),
    ("dns-name", round_trip_versioned::<MaxString128>),
    ("drep", round_trip_decode_stored_encode_versioned::<DRep>),
    ("drep-credential", round_trip_decode_stored_encode_versioned::<Credential>),
    ("drep-voting-thresholds", round_trip_decode_stored_encode_versioned::<DRepVotingThresholds>),
    ("epoch", round_trip_versioned::<Epoch>),
    ("ex-unit-prices", round_trip_decode_stored_encode_versioned::<ExUnitPrices>),
    ("ex-units", round_trip_decode_stored_encode_versioned::<ExUnits>),
    ("gov-action", round_trip_decode_stored_encode_versioned::<GovernanceAction>),
    ("gov-action-id", round_trip_decode_stored_encode_versioned::<ProposalId>),
    ("guardrails-script-hash", round_trip_versioned::<Hash<{ size::SCRIPT }>>),
    ("hash28", round_trip_versioned::<Hash<{ size::CREDENTIAL }>>),
    ("hash32", round_trip_versioned::<Hash<{ size::TRANSACTION_BODY }>>),
    ("header", round_trip_versioned::<Header>),
    ("header-body", round_trip_versioned::<HeaderBody>),
    ("ipv4", round_trip_versioned::<IPv4>),
    ("ipv6", round_trip_versioned::<IPv6>),
    ("kes-period", round_trip_versioned::<KesPeriod>),
    ("kes-vkey", round_trip_versioned::<VerificationKey>),
    ("language", round_trip::<PlutusVersion>),
    ("major-protocol-version", round_trip_versioned::<MajorProtocolVersion>),
    ("metadata", round_trip_versioned::<AuxiliaryData>),
    ("metadatum", round_trip_versioned::<Metadatum>),
    ("mint", round_trip_decode_stored_encode_versioned::<Mint>),
    ("native-script", round_trip_versioned::<NativeScript>),
    ("network-id", round_trip_decode_with_no_context_encode_versioned::<Network>),
    ("nonnegative-interval", round_trip_versioned::<RationalNumber>),
    ("nonzero-int64", round_trip_versioned::<NonZeroInt>),
    ("operational-cert", round_trip_versioned::<OperationalCert>),
    ("plutus-data", round_trip_versioned::<MemoizedPlutusData>),
    ("plutus-v1-script", round_trip_versioned::<PlutusScript<1>>),
    ("plutus-v2-script", round_trip_versioned::<PlutusScript<2>>),
    ("plutus-v3-script", round_trip_versioned::<PlutusScript<3>>),
    ("policy-id", round_trip_versioned::<Hash<{ size::SCRIPT }>>),
    ("pool-keyhash", round_trip_versioned::<PoolId>),
    ("pool-metadata", round_trip_decode_stored_encode_versioned::<PoolMetadata>),
    ("pool-voting-thresholds", round_trip_decode_stored_encode_versioned::<PoolVotingThresholds>),
    ("positive-coin", round_trip_versioned::<PositiveCoin>),
    ("proposal-procedure", round_trip_decode_stored_encode_versioned::<Proposal>),
    ("proposal-procedures", round_trip_decode_stored_encode_versioned::<Proposals>),
    ("protocol-param-update", round_trip_decode_stored_encode_versioned::<ProtocolParamUpdate>),
    ("protocol-version", round_trip_versioned::<ProtocolVersion>),
    ("redeemer", round_trip_decode_stored_encode_versioned::<Redeemer>),
    ("redeemers", round_trip_versioned::<Redeemers>),
    ("relay", round_trip_decode_stored_encode_versioned::<Relay>),
    ("reward-account", round_trip_versioned::<RewardAccount>),
    ("script", round_trip_versioned::<MemoizedScript>),
    ("script-data-hash", round_trip_versioned::<Hash<32>>),
    ("script-hash", round_trip_versioned::<Hash<{ size::SCRIPT }>>),
    ("signature", round_trip_versioned::<Ed25519Signature>),
    ("slot", round_trip_versioned::<Slot>),
    ("stake-credential", round_trip_decode_stored_encode_versioned::<Credential>),
    ("transaction", round_trip_versioned::<Transaction>),
    ("transaction-body", round_trip_versioned::<TransactionBody>),
    ("transaction-id", round_trip_versioned::<TransactionId>),
    ("transaction-input", round_trip_decode_stored_encode_versioned::<TransactionInput>),
    ("transaction-output", round_trip_versioned::<MemoizedTransactionOutput>),
    ("transaction-witness-set", round_trip_versioned::<WitnessSet>),
    ("unit-interval", round_trip_versioned::<UnitRationalNumber>),
    ("url", round_trip_versioned::<MaxString128>),
    ("value", round_trip_versioned::<Value>),
    ("vkey", round_trip_versioned::<VerificationKey>),
    ("vkeywitness", round_trip_versioned::<VerificationKeyWitness>),
    ("vote", round_trip_decode_stored_encode_versioned::<Vote>),
    ("voter", round_trip_decode_stored_encode_versioned::<Voter>),
    ("voting-procedure", round_trip_decode_stored_encode_versioned::<VotingProcedure>),
    ("voting-procedures", round_trip_decode_stored_encode_versioned::<VotingProcedures>),
    ("vrf-keyhash", round_trip_versioned::<Hash<{ size::VRF_KEY }>>),
    ("vrf-vkey", round_trip_versioned::<VerificationKey>),
    ("withdrawals", round_trip_versioned::<Withdrawals>),
];

/// Rules of the Dijkstra corpus that amaru does not check yet. They describe types that only exist for Leios.
pub const NOT_IMPLEMENTED_RULES: &[&str] = &[
    "account-balance-interval",
    "account-balance-intervals",
    "eb-references",
    "mempool-transaction",
    "sub-transaction-body",
];

/// Fail when the corpus carries a rule that amaru neither checks nor knowingly skips.
pub fn check_no_unknown_rules(root: &Path) -> anyhow::Result<()> {
    let known: BTreeSet<&str> =
        RULES.iter().map(|(name, _)| *name).chain(NOT_IMPLEMENTED_RULES.iter().copied()).collect();
    for entry in read_directory(root)? {
        if !entry.path().is_dir() {
            continue;
        }
        let name = normalize_rule_name(&entry.file_name().to_string_lossy());
        if !known.contains(name.as_str()) {
            anyhow::bail!("corpus contains the unknown rule `{name}`; add it to RULES");
        }
    }
    Ok(())
}

/// Check that the corpus samples for a rule round-trip through amaru as expected, returning the results.
pub fn check_rule(
    test_configuration: &TestConfiguration,
    rule: &str,
    round_trip: &RoundTrip,
) -> anyhow::Result<TestResults> {
    // A rule can exist in one corpus only, for instance the Dijkstra block rules.
    if !test_configuration.has_rule(rule)? {
        return Ok(TestResults::new());
    }
    let tests = test_configuration.read_tests_for(rule)?;
    let mut test_results = TestResults::new();

    for test_key in tests {
        let to_decode = test_key.read_bytes()?;
        let expected_cbor = test_key.read_expected_cbor()?;
        let actual_cbor = round_trip(&to_decode, test_configuration.protocol_version());
        test_results.update(&test_key, &to_decode, actual_cbor, expected_cbor)?;
    }
    Ok(test_results)
}

/// Describe the failures that the run must not have, or `None` when there are none: the failures that are not
/// acknowledged, and the acknowledgements that are stale, i.e. for failures that did not occur in this run.
pub fn unacknowledged_failures(test_results: &TestResults) -> Option<String> {
    let unacknowledged =
        test_results.unacknowledged.iter().map(|(rule, class)| format!("{}: {}", rule, class)).collect::<Vec<_>>();
    if !unacknowledged.is_empty() {
        return Some(format!(
            "\n❌ {}/{} samples did not match their expectation but\n   {}\n\n{}\n\n",
            test_results.failures.len(),
            test_results.total(),
            pluralize(
                unacknowledged.len(),
                "1 rule failure was not acknowledged",
                "{} rule failures were not acknowledged"
            ),
            unacknowledged.join("\n")
        ));
    }

    let stale =
        test_results.stale.iter().map(|failure| format!("{}: {}", failure.rule, failure.class)).collect::<Vec<_>>();
    if !stale.is_empty() {
        return Some(format!(
            "\n❌ {}/{} samples did not match their expectation.\n   no unacknowledged rule failures but {}\n\n{}\n\n",
            test_results.failures.len(),
            test_results.total(),
            pluralize(stale.len(), "there is 1 stale acknowledgement", "there are {} stale acknowledgements"),
            stale.join("\n")
        ));
    }
    None
}

/// Return a pluralized string based on the count.
fn pluralize(count: usize, singular: &str, plural: &str) -> String {
    if count == 1 { singular.to_string() } else { plural.replace("{}", &count.to_string()) }
}
