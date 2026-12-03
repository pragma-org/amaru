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
    round_trip_without_context,
};

/// List of rules the corpus carries, and the round-trip function to use for each.
/// The round-trip function decodes a sample and re-encodes it, returning the re-encoded bytes.
/// The suite normalizes and compares those bytes against the expected bytes in the corpus.
pub const RULES: &[(&str, RoundTrip)] = &[
    ("constr-plutus-data", round_trip::<Constr<PlutusData>>),
    ("multiasset-positive-coin", round_trip::<Multiasset<PositiveCoin>>),
    ("addr-keyhash", round_trip::<Hash<{ size::KEY }>>),
    ("address", round_trip::<Address>),
    ("alonzo-transaction-output", round_trip::<MemoizedTransactionOutput>),
    ("anchor", round_trip::<Anchor>),
    ("asset-name", round_trip::<AssetName>),
    ("auxiliary-data", round_trip::<AuxiliaryData>),
    ("auxiliary-data-array", round_trip::<AuxiliaryData>),
    ("auxiliary-data-hash", round_trip::<Hash<{ AuxiliaryData::HASH_SIZE }>>),
    ("auxiliary-data-map", round_trip::<AuxiliaryData>),
    ("auxiliary-scripts", round_trip::<Vec<NativeScript>>),
    ("babbage-transaction-output", round_trip::<MemoizedTransactionOutput>),
    ("big-int", round_trip::<BigInt>),
    ("block", round_trip_block),
    ("block-body", round_trip::<BlockBody>),
    ("block-number", round_trip::<BlockHeight>),
    ("block-transaction", round_trip::<BlockTransaction>),
    ("bootstrap-witness", round_trip::<BootstrapWitness>),
    ("bounded-bytes", round_trip::<BoundedBytes>),
    ("certificate", round_trip::<Certificate>),
    ("certificates", round_trip::<Certificates>),
    ("coin", round_trip::<Lovelace>),
    ("committee-cold-credential", round_trip::<Credential>),
    ("committee-hot-credential", round_trip::<Credential>),
    ("constitution", round_trip::<Constitution>),
    ("cost-models", round_trip::<CostModels>),
    ("credential", round_trip::<Credential>),
    ("data", round_trip::<InlineData>),
    ("datum-option", round_trip::<MemoizedDatum>),
    ("dns-name", round_trip::<MaxString128>),
    ("drep", round_trip::<DRep>),
    ("drep-credential", round_trip::<Credential>),
    ("drep-voting-thresholds", round_trip::<DRepVotingThresholds>),
    ("eb-references-announcement", round_trip::<EbReferencesAnnouncement>),
    ("epoch", round_trip::<Epoch>),
    ("ex-unit-prices", round_trip::<ExUnitPrices>),
    ("ex-units", round_trip::<ExUnits>),
    ("gov-action", round_trip::<GovernanceAction>),
    ("gov-action-id", round_trip::<ProposalId>),
    ("guardrails-script-hash", round_trip::<Hash<{ size::SCRIPT }>>),
    ("hash28", round_trip::<Hash<{ size::CREDENTIAL }>>),
    ("hash32", round_trip::<Hash<{ size::TRANSACTION_BODY }>>),
    ("header", round_trip::<Header>),
    ("header-body", round_trip::<HeaderBody>),
    ("header-version-info", round_trip::<HeaderVersionInfo>),
    ("ipv4", round_trip::<IPv4>),
    ("ipv6", round_trip::<IPv6>),
    ("kes-period", round_trip::<KesPeriod>),
    ("kes-vkey", round_trip::<VerificationKey>),
    ("language", round_trip::<PlutusVersion>),
    ("major-protocol-version", round_trip::<MajorProtocolVersion>),
    ("metadata", round_trip::<AuxiliaryData>),
    ("metadatum", round_trip::<Metadatum>),
    ("mint", round_trip::<Mint>),
    ("native-script", round_trip::<NativeScript>),
    ("network-id", round_trip::<Network>),
    ("nonnegative-interval", round_trip::<RationalNumber>),
    ("nonzero-int64", round_trip::<NonZeroInt>),
    ("operational-cert", round_trip::<OperationalCert>),
    ("plutus-data", round_trip::<MemoizedPlutusData>),
    ("plutus-v1-script", round_trip::<PlutusScript<1>>),
    ("plutus-v2-script", round_trip::<PlutusScript<2>>),
    ("plutus-v3-script", round_trip::<PlutusScript<3>>),
    ("policy-id", round_trip::<Hash<{ size::SCRIPT }>>),
    ("pool-keyhash", round_trip::<PoolId>),
    ("pool-metadata", round_trip::<PoolMetadata>),
    ("pool-voting-thresholds", round_trip::<PoolVotingThresholds>),
    ("positive-coin", round_trip::<PositiveCoin>),
    ("proposal-procedure", round_trip::<Proposal>),
    ("proposal-procedures", round_trip::<Proposals>),
    ("protocol-param-update", round_trip::<ProtocolParamUpdate>),
    ("protocol-version", round_trip::<ProtocolVersion>),
    ("redeemer", round_trip::<Redeemer>),
    ("redeemers", round_trip::<Redeemers>),
    ("relay", round_trip::<Relay>),
    ("reward-account", round_trip::<RewardAccount>),
    ("script", round_trip::<MemoizedScript>),
    ("script-data-hash", round_trip::<Hash<32>>),
    ("script-hash", round_trip::<Hash<{ size::SCRIPT }>>),
    ("signature", round_trip::<Ed25519Signature>),
    ("slot", round_trip::<Slot>),
    ("stake-credential", round_trip::<Credential>),
    ("transaction", round_trip::<Transaction>),
    ("transaction-body", round_trip::<TransactionBody>),
    ("transaction-id", round_trip_without_context::<TransactionId>),
    ("transaction-input", round_trip::<TransactionInput>),
    ("transaction-output", round_trip::<MemoizedTransactionOutput>),
    ("transaction-witness-set", round_trip::<WitnessSet>),
    ("unit-interval", round_trip::<UnitRationalNumber>),
    ("url", round_trip::<MaxString128>),
    ("value", round_trip::<Value>),
    ("vkey", round_trip::<VerificationKey>),
    ("vkeywitness", round_trip::<VerificationKeyWitness>),
    ("vote", round_trip::<Vote>),
    ("voter", round_trip::<Voter>),
    ("voting-procedure", round_trip::<VotingProcedure>),
    ("voting-procedures", round_trip::<VotingProcedures>),
    ("vrf-keyhash", round_trip::<Hash<{ size::VRF_KEY }>>),
    ("vrf-vkey", round_trip::<VerificationKey>),
    ("withdrawals", round_trip::<Withdrawals>),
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
